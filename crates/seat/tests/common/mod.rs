// HyperWM: a mock org.freedesktop.login1
// peer for the logind backend tests. It is a zbus server on one end of a
// socketpair; the backend gets the other end as a peer-to-peer connection, so
// no bus daemon, logind or elogind is involved.

// PORT: zbus 5.19 deprecates the std `UnixStream` form of `unix_stream` only to keep the `tokio` feature buildable; this crate never enables it
#![allow(dead_code, deprecated)]

use std::collections::HashMap;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, Value};
use zbus::{fdo, interface};

pub const SESSION_PATH: &str = "/org/freedesktop/login1/session/_31";
pub const SEAT_PATH: &str = "/org/freedesktop/login1/seat/seat0";
pub const USER_PATH: &str = "/org/freedesktop/login1/user/_1000";

/// What the mock saw and how it should behave.
pub struct MockState {
    pub calls: Mutex<Vec<String>>,
    pub active: AtomicBool,
    pub fail_take_control: AtomicBool,
    pub no_session_for_pid: AtomicBool,
    pub device_file: PathBuf,
}

impl MockState {
    pub fn new(device_name: &str, active: bool) -> Arc<MockState> {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("logind_backend");
        fs::create_dir_all(&dir).unwrap();
        let device_file = dir.join(device_name);
        fs::write(&device_file, b"device contents").unwrap();
        Arc::new(MockState {
            calls: Mutex::new(Vec::new()),
            active: AtomicBool::new(active),
            fail_take_control: AtomicBool::new(false),
            no_session_for_pid: AtomicBool::new(false),
            device_file,
        })
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: impl Into<String>) {
        self.calls.lock().unwrap().push(call.into());
    }
}

struct Manager(Arc<MockState>);

#[interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    fn get_session(&self, id: &str) -> fdo::Result<OwnedObjectPath> {
        self.0.record(format!("GetSession {id}"));
        if id != "31" {
            return Err(fdo::Error::Failed(format!("No session '{id}' known")));
        }
        Ok(ObjectPath::try_from(SESSION_PATH).unwrap().into())
    }

    fn get_seat(&self, id: &str) -> fdo::Result<OwnedObjectPath> {
        self.0.record(format!("GetSeat {id}"));
        Ok(ObjectPath::try_from(SEAT_PATH).unwrap().into())
    }

    #[zbus(name = "GetSessionByPID")]
    fn get_session_by_pid(&self, pid: u32) -> fdo::Result<OwnedObjectPath> {
        self.0
            .record(format!("GetSessionByPID {}", pid == std::process::id()));
        if self.0.no_session_for_pid.load(Ordering::SeqCst) {
            return Err(fdo::Error::Failed(
                "PID does not belong to any known session".into(),
            ));
        }
        Ok(ObjectPath::try_from(SESSION_PATH).unwrap().into())
    }

    fn get_user(&self, uid: u32) -> fdo::Result<OwnedObjectPath> {
        self.0.record(format!(
            "GetUser {}",
            uid == rustix::process::getuid().as_raw()
        ));
        Ok(ObjectPath::try_from(USER_PATH).unwrap().into())
    }
}

struct Session(Arc<MockState>);

#[interface(name = "org.freedesktop.login1.Session")]
impl Session {
    fn take_control(&self, force: bool) -> fdo::Result<()> {
        self.0.record(format!("TakeControl {force}"));
        if self.0.fail_take_control.load(Ordering::SeqCst) {
            return Err(fdo::Error::AccessDenied(
                "Session is not in the foreground".into(),
            ));
        }
        Ok(())
    }

    fn release_control(&self) {
        self.0.record("ReleaseControl");
    }

    fn set_type(&self, type_: &str) {
        self.0.record(format!("SetType {type_}"));
    }

    fn take_device(&self, major: u32, minor: u32) -> fdo::Result<(OwnedFd, bool)> {
        self.0.record(format!("TakeDevice {major} {minor}"));
        let file =
            fs::File::open(&self.0.device_file).map_err(|e| fdo::Error::Failed(e.to_string()))?;
        Ok((std::os::fd::OwnedFd::from(file).into(), false))
    }

    fn release_device(&self, major: u32, minor: u32) {
        self.0.record(format!("ReleaseDevice {major} {minor}"));
    }

    fn pause_device_complete(&self, major: u32, minor: u32) {
        self.0
            .record(format!("PauseDeviceComplete {major} {minor}"));
    }

    #[zbus(property)]
    fn active(&self) -> bool {
        self.0.record("Get Active");
        self.0.active.load(Ordering::SeqCst)
    }

    #[zbus(property)]
    fn id(&self) -> String {
        "31".into()
    }

    #[zbus(property)]
    fn seat(&self) -> (String, OwnedObjectPath) {
        (
            "seat0".into(),
            ObjectPath::try_from(SEAT_PATH).unwrap().into(),
        )
    }
}

struct Seat(Arc<MockState>);

#[interface(name = "org.freedesktop.login1.Seat")]
impl Seat {
    fn switch_to(&self, vtnr: u32) {
        self.0.record(format!("SwitchTo {vtnr}"));
    }
}

struct User;

#[interface(name = "org.freedesktop.login1.User")]
impl User {
    #[zbus(property)]
    fn display(&self) -> (String, OwnedObjectPath) {
        (
            "31".into(),
            ObjectPath::try_from(SESSION_PATH).unwrap().into(),
        )
    }
}

/// A running mock peer; the client end is `client`.
pub struct MockLogind {
    pub state: Arc<MockState>,
    pub server: Connection,
    pub client: Option<Connection>,
}

impl MockLogind {
    pub fn start(state: Arc<MockState>) -> MockLogind {
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let served = state.clone();
        let server = std::thread::spawn(move || {
            Builder::unix_stream(server_stream)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at("/org/freedesktop/login1", Manager(served.clone()))
                .unwrap()
                .serve_at(SESSION_PATH, Session(served.clone()))
                .unwrap()
                .serve_at(SEAT_PATH, Seat(served))
                .unwrap()
                .serve_at(USER_PATH, User)
                .unwrap()
                .build()
                .unwrap()
        });
        let client = Builder::unix_stream(client_stream).p2p().build().unwrap();
        MockLogind {
            state,
            server: server.join().unwrap(),
            client: Some(client),
        }
    }

    pub fn take_client(&mut self) -> Connection {
        self.client.take().unwrap()
    }

    /// Emits `PauseDevice` on the session.
    pub fn pause_device(&self, major: u32, minor: u32, type_: &str) {
        self.server
            .emit_signal(
                None::<&str>,
                SESSION_PATH,
                "org.freedesktop.login1.Session",
                "PauseDevice",
                &(major, minor, type_),
            )
            .unwrap();
    }

    /// Emits `PropertiesChanged` with `Active` in the changed dictionary.
    pub fn active_changed(&self, value: bool) {
        self.state.active.store(value, Ordering::SeqCst);
        let mut changed: HashMap<&str, Value<'_>> = HashMap::new();
        changed.insert("Active", Value::Bool(value));
        self.server
            .emit_signal(
                None::<&str>,
                SESSION_PATH,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &(
                    "org.freedesktop.login1.Session",
                    changed,
                    Vec::<&str>::new(),
                ),
            )
            .unwrap();
    }

    /// Emits `PropertiesChanged` with `Active` only in the invalidated list.
    pub fn active_invalidated(&self, value: bool) {
        self.state.active.store(value, Ordering::SeqCst);
        let changed: HashMap<&str, Value<'_>> = HashMap::new();
        self.server
            .emit_signal(
                None::<&str>,
                SESSION_PATH,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &("org.freedesktop.login1.Session", changed, vec!["Active"]),
            )
            .unwrap();
    }

    /// Emits `PropertiesChanged` for another interface, which must be ignored.
    pub fn other_interface_changed(&self) {
        let mut changed: HashMap<&str, Value<'_>> = HashMap::new();
        changed.insert("Active", Value::Bool(false));
        self.server
            .emit_signal(
                None::<&str>,
                SESSION_PATH,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &("org.freedesktop.login1.Seat", changed, Vec::<&str>::new()),
            )
            .unwrap();
    }
}
