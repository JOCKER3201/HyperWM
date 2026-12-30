// Ported from seatd 0.9.3 (MIT):
//   libseat/backend/logind.c
// See LICENSES/seatd-MIT.txt.
//
// PORT: sd-bus, sd-login and libsystemd are replaced by the `zbus` blocking API and the org.freedesktop.login1 D-Bus interface, so systemd-logind and elogind work alike
// PORT: `sd_pid_get_session`, `sd_uid_get_display`, `sd_session_is_active` and `sd_session_get_seat` become the Manager methods GetSessionByPID and GetUser and the Session and User properties Id, Seat and Display
// PORT: sd-bus dispatches signal handlers inside `sd_bus_process`; zbus reads on its own thread, so one watcher thread parses the session's signals into plain events and wakes an eventfd, and `dispatch` runs them on the caller's thread
// PORT: one match rule (sender and session path, any interface and member) feeds one watcher thread instead of one rule and thread per signal, because two threads could queue PauseDevice and PropertiesChanged out of bus order
// PORT: `get_fd` returns that eventfd instead of the bus socket, and `check_pending_events` (ping to wake the caller) is replaced by the eventfd being signalled whenever events are queued
// PORT: `dispatch` returns the number of handled events instead of the number of bus messages processed
// PORT: close_device maps the device id (the fd number) to the (major, minor) recorded at open time instead of `fstat` on the raw fd
// PORT: the session and seat paths are looked up before the seat name is read, because the Session object path is needed for that property
// PORT: `open_seat_on_connection` is public so a caller can supply an already authenticated connection (a peer-to-peer one in tests)

//! The logind backend: takes control of the caller's logind session and
//! opens devices through `TakeDevice`, on systemd-logind or elogind.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustix::event::{EventfdFlags, PollFlags};
use rustix::io::Errno;
use zbus::MatchRule;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::{Message, Type};
use zbus::zvariant::{self, DynamicType, OwnedObjectPath, OwnedValue, Value};

use super::poll_one;
use crate::libseat::{Libseat, Result, SeatImpl, SeatListener};
use crate::log::{log_debug, log_error, log_info};

const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const MANAGER_INTERFACE: &str = "org.freedesktop.login1.Manager";
const SESSION_INTERFACE: &str = "org.freedesktop.login1.Session";
const SEAT_INTERFACE: &str = "org.freedesktop.login1.Seat";
const USER_INTERFACE: &str = "org.freedesktop.login1.User";
const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";

/// A parsed bus signal, queued by a watcher thread for `dispatch`.
#[derive(Debug)]
enum Event {
    /// `PauseDevice(major, minor, type)` on the session.
    PauseDevice {
        major: u32,
        minor: u32,
        type_: String,
    },
    /// `Active` in the changed-properties dictionary of `PropertiesChanged`.
    ActiveChanged(bool),
    /// `Active` in the invalidated-properties list: the value must be fetched.
    ActiveInvalidated,
}

/// State shared with the watcher threads.
struct Shared {
    queue: Mutex<VecDeque<Event>>,
    wake: OwnedFd,
    stopping: AtomicBool,
    closed: AtomicBool,
}

impl Shared {
    fn notify(&self) {
        // The eventfd is non-blocking; a full counter already means "readable".
        let _ = rustix::io::write(&self.wake, &1u64.to_ne_bytes());
    }

    fn push(&self, event: Event) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(event);
        self.notify();
    }

    fn clear_wake(&self) {
        let mut buf = [0u8; 8];
        let _ = rustix::io::read(&self.wake, &mut buf);
    }

    fn take(&self) -> VecDeque<Event> {
        std::mem::take(&mut *self.queue.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// `struct backend_logind`.
pub struct BackendLogind {
    conn: Connection,
    seat_listener: SeatListener,
    self_: Weak<BackendLogind>,

    #[allow(dead_code)]
    id: String,
    seat: String,
    path: String,
    seat_path: String,

    active: Cell<bool>,
    initial_setup: Cell<bool>,

    shared: Arc<Shared>,
    devices: RefCell<HashMap<i32, (u32, u32)>>,
}

/// Maps a bus error to the errno sd-bus would have returned.
fn errno_from_error(error: &zbus::Error) -> Errno {
    match error {
        zbus::Error::InputOutput(e) => e
            .raw_os_error()
            .and_then(Errno::try_from_raw_os_error)
            .unwrap_or(Errno::IO),
        zbus::Error::MethodError(name, _, _) => match name.as_str() {
            "org.freedesktop.DBus.Error.NoMemory" => Errno::NOMEM,
            "org.freedesktop.DBus.Error.ServiceUnknown" => Errno::HOSTUNREACH,
            "org.freedesktop.DBus.Error.NameHasNoOwner" => Errno::NXIO,
            "org.freedesktop.DBus.Error.NoReply"
            | "org.freedesktop.DBus.Error.Timeout"
            | "org.freedesktop.DBus.Error.TimedOut" => Errno::TIMEDOUT,
            "org.freedesktop.DBus.Error.IOError" => Errno::IO,
            "org.freedesktop.DBus.Error.BadAddress" => Errno::ADDRNOTAVAIL,
            "org.freedesktop.DBus.Error.NotSupported" => Errno::OPNOTSUPP,
            "org.freedesktop.DBus.Error.LimitsExceeded" => Errno::NOBUFS,
            "org.freedesktop.DBus.Error.AccessDenied"
            | "org.freedesktop.DBus.Error.AuthFailed"
            | "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired" => Errno::ACCESS,
            "org.freedesktop.DBus.Error.NoServer" => Errno::HOSTDOWN,
            "org.freedesktop.DBus.Error.NoNetwork" => Errno::NONET,
            "org.freedesktop.DBus.Error.AddressInUse" => Errno::ADDRINUSE,
            "org.freedesktop.DBus.Error.Disconnected" => Errno::CONNRESET,
            "org.freedesktop.DBus.Error.InvalidArgs"
            | "org.freedesktop.DBus.Error.InvalidSignature"
            | "org.freedesktop.DBus.Error.MatchRuleInvalid" => Errno::INVAL,
            "org.freedesktop.DBus.Error.FileNotFound"
            | "org.freedesktop.DBus.Error.MatchRuleNotFound" => Errno::NOENT,
            "org.freedesktop.DBus.Error.FileExists" => Errno::EXIST,
            "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownProperty" => Errno::BADR,
            "org.freedesktop.DBus.Error.PropertyReadOnly" => Errno::ROFS,
            "org.freedesktop.DBus.Error.UnixProcessIdUnknown" => Errno::SRCH,
            "org.freedesktop.DBus.Error.InconsistentMessage" => Errno::BADMSG,
            // org.freedesktop.DBus.Error.Failed and everything unknown
            _ => Errno::ACCESS,
        },
        zbus::Error::Unsupported => Errno::OPNOTSUPP,
        zbus::Error::Variant(_)
        | zbus::Error::InvalidReply
        | zbus::Error::ExcessData
        | zbus::Error::IncorrectEndian => Errno::BADMSG,
        zbus::Error::Names(_) | zbus::Error::InvalidMatchRule => Errno::INVAL,
        _ => Errno::IO,
    }
}

/// `sd_bus_call_method` on the login1 service.
fn call_method<B>(
    conn: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &B,
) -> zbus::Result<Message>
where
    B: serde::Serialize + DynamicType,
{
    conn.call_method(Some(LOGIND), path, Some(interface), method, body)
}

/// `Get` on `org.freedesktop.DBus.Properties`, returning the variant's value.
fn get_property(
    conn: &Connection,
    path: &str,
    interface: &str,
    name: &str,
) -> zbus::Result<OwnedValue> {
    let msg = call_method(conn, path, PROPERTIES_INTERFACE, "Get", &(interface, name))?;
    msg.body().deserialize::<OwnedValue>()
}

/// Reads an `(s, o)` struct property and returns its string.
fn struct_property_id(value: &OwnedValue) -> Option<String> {
    let structure = value.downcast_ref::<&zvariant::Structure>().ok()?;
    let first = structure.fields().first()?;
    first.downcast_ref::<&str>().ok().map(str::to_owned)
}

impl BackendLogind {
    fn as_libseat(&self) -> Libseat {
        Libseat::new(
            self.self_
                .upgrade()
                .expect("backend is alive while dispatching"),
        )
    }

    fn session_get_active(&self) -> Result<bool> {
        let value =
            get_property(&self.conn, &self.path, SESSION_INTERFACE, "Active").map_err(|e| {
                log_error!("Could not check if session is active: {}", e);
                errno_from_error(&e)
            })?;
        bool::try_from(value).map_err(|_| {
            log_error!("Could not parse D-Bus response: {}", Errno::BADMSG);
            Errno::BADMSG
        })
    }

    fn session_take_control(&self) -> Result<()> {
        call_method(
            &self.conn,
            &self.path,
            SESSION_INTERFACE,
            "TakeControl",
            &false,
        )
        .map(|_| ())
        .map_err(|e| {
            log_error!("Could not take control of session: {}", e);
            errno_from_error(&e)
        })
    }

    fn session_release_control(&self) {
        if let Err(e) = call_method(
            &self.conn,
            &self.path,
            SESSION_INTERFACE,
            "ReleaseControl",
            &(),
        ) {
            log_error!("Could not release control of session: {}", e);
        }
    }

    fn session_set_type(&self, type_: &str) -> Result<()> {
        call_method(&self.conn, &self.path, SESSION_INTERFACE, "SetType", &type_)
            .map(|_| ())
            .map_err(|e| {
                log_error!("Could not set session type: {}", e);
                errno_from_error(&e)
            })
    }

    fn set_active(&self, active: bool) {
        if self.active.get() == active {
            return;
        }

        self.active.set(active);
        if active {
            log_info!("Enabling seat");
            (self.seat_listener.enable_seat.clone())(&self.as_libseat());
        } else {
            log_info!("Disabling seat");
            (self.seat_listener.disable_seat.clone())(&self.as_libseat());
        }
    }

    fn handle_pause_device(&self, major: u32, minor: u32, type_: &str) {
        // The device pause is associated with one of three causes:
        // - gone, which indicates that the device has been removed
        // - force, which indicates that our access to the device has been removed
        // - pause, which asks us to gracefully give up access to the device
        let gone = type_ == "gone";
        let pause = type_ == "pause";
        if gone {
            log_debug!("Device removed: {}:{}", major, minor);
            return;
        }

        log_debug!("Device paused ({}): {}:{}", type_, major, minor);

        if pause {
            // We need to send PauseDeviceComplete after suspending devices. For
            // now, let's assume that running the disable_seat handler will close
            // everything immediately. The "right" thing to do is to queue up
            // pause completions until the seat user called disable_seat to
            // acknowledge the session being dead. When "force" is sent, we don't
            // need to ack and can just rely on the coming Active session
            // property change.
            self.set_active(false);
            if let Err(e) = call_method(
                &self.conn,
                &self.path,
                SESSION_INTERFACE,
                "PauseDeviceComplete",
                &(major, minor),
            ) {
                log_error!("Could not send PauseDeviceComplete signal: {}", e);
            }
        }
    }

    fn handle_event(&self, event: Event) {
        match event {
            Event::PauseDevice {
                major,
                minor,
                type_,
            } => self.handle_pause_device(major, minor, &type_),
            Event::ActiveChanged(value) => {
                log_debug!("{} state changed: {}", "Active", value as i32);
                self.set_active(value);
            }
            Event::ActiveInvalidated => {
                match get_property(&self.conn, &self.path, SESSION_INTERFACE, "Active") {
                    Ok(value) => {
                        if let Ok(value) = bool::try_from(value) {
                            log_debug!("{} state changed: {}", "Active", value as i32);
                            self.set_active(value);
                        }
                    }
                    Err(e) => log_error!("Could not get '{}' property: {}", "Active", e),
                }
            }
        }
    }

    /// Runs the queued events; returns how many ran.
    fn process_events(&self) -> usize {
        self.shared.clear_wake();
        let mut total = 0;
        loop {
            let events = self.shared.take();
            if events.is_empty() {
                break;
            }
            for event in events {
                self.handle_event(event);
                total += 1;
            }
        }
        total
    }
}

impl Drop for BackendLogind {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        let _ = self.conn.clone().close();
    }
}

impl SeatImpl for BackendLogind {
    fn disable_seat(&self) -> Result<()> {
        Ok(())
    }

    fn close_seat(&self) -> Result<()> {
        self.session_release_control();
        // `destroy`: stop the watchers and drop the bus connection.
        self.shared.stopping.store(true, Ordering::SeqCst);
        let _ = self.conn.clone().close();
        Ok(())
    }

    fn seat_name(&self) -> &str {
        &self.seat
    }

    fn open_device(&self, path: &Path) -> Result<(i32, OwnedFd)> {
        let st = match rustix::fs::stat(path) {
            Ok(st) => st,
            Err(e) => {
                log_error!("Could not stat path '{}'", path.display());
                return Err(e);
            }
        };
        let (major, minor) = (rustix::fs::major(st.st_rdev), rustix::fs::minor(st.st_rdev));

        let msg = call_method(
            &self.conn,
            &self.path,
            SESSION_INTERFACE,
            "TakeDevice",
            &(major, minor),
        )
        .map_err(|e| {
            log_error!("Could not take device: {}", e);
            errno_from_error(&e)
        })?;

        let (fd, _paused): (zvariant::OwnedFd, bool) = msg.body().deserialize().map_err(|e| {
            log_error!("Could not parse D-Bus response: {}", e);
            Errno::BADMSG
        })?;

        // The original fd seems to be closed when the message is freed so we
        // just clone it.
        let original: OwnedFd = fd.into();
        let tmpfd = rustix::io::fcntl_dupfd_cloexec(&original, 0).inspect_err(|e| {
            log_error!("Could not duplicate fd: {}", e);
        })?;

        let device_id = tmpfd.as_raw_fd();
        self.devices.borrow_mut().insert(device_id, (major, minor));
        Ok((device_id, tmpfd))
    }

    fn close_device(&self, device_id: i32) -> Result<()> {
        if device_id < 0 {
            return Err(Errno::INVAL);
        }

        let Some((major, minor)) = self.devices.borrow().get(&device_id).copied() else {
            log_error!("Could not stat fd {}", device_id);
            return Err(Errno::BADF);
        };

        call_method(
            &self.conn,
            &self.path,
            SESSION_INTERFACE,
            "ReleaseDevice",
            &(major, minor),
        )
        .map(|_| ())
        .map_err(|e| {
            log_error!("Could not close device: {}", e);
            errno_from_error(&e)
        })?;

        // PORT: forget the id once released, so a second close fails with EBADF like `fstat` on a closed fd would
        self.devices.borrow_mut().remove(&device_id);
        Ok(())
    }

    fn switch_session(&self, s: i32) -> Result<()> {
        if s < 0 {
            return Err(Errno::INVAL);
        }

        call_method(
            &self.conn,
            &self.seat_path,
            SEAT_INTERFACE,
            "SwitchTo",
            &(s as u32),
        )
        .map(|_| ())
        .map_err(|e| {
            log_error!("Could not switch session: {}", e);
            errno_from_error(&e)
        })
    }

    fn get_fd(&self) -> Result<RawFd> {
        Ok(self.shared.wake.as_raw_fd())
    }

    fn dispatch(&self, timeout: i32) -> Result<usize> {
        if self.initial_setup.get() {
            self.initial_setup.set(false);
            if self.active.get() {
                (self.seat_listener.enable_seat.clone())(&self.as_libseat());
            } else {
                (self.seat_listener.disable_seat.clone())(&self.as_libseat());
            }
        }

        let mut total_dispatched = self.process_events();
        if total_dispatched == 0 && timeout != 0 {
            if self.shared.closed.load(Ordering::SeqCst) {
                return Err(Errno::CONNRESET);
            }
            match poll_one(self.shared.wake.as_fd(), PollFlags::IN, timeout) {
                Ok(revents) => {
                    if revents.intersects(PollFlags::ERR | PollFlags::HUP) {
                        log_error!("Could not poll connection: {}", Errno::CONNRESET);
                        return Err(Errno::CONNRESET);
                    }
                }
                Err(Errno::AGAIN | Errno::INTR) => {}
                Err(e) => {
                    log_error!("Could not poll connection: {}", e);
                    return Err(e);
                }
            }
            total_dispatched += self.process_events();
        }
        if total_dispatched == 0 && self.shared.closed.load(Ordering::SeqCst) {
            return Err(Errno::CONNRESET);
        }
        Ok(total_dispatched)
    }
}

/// Turns the logind signals of the session into queued events: `PauseDevice`
/// and `PropertiesChanged`; every other signal (`ResumeDevice`, `Lock`, ...)
/// is ignored, as upstream has no match for it.
fn parse_signal(msg: &Message) -> Vec<Event> {
    let header = msg.header();
    match (
        header.interface().map(|i| i.as_str()),
        header.member().map(|m| m.as_str()),
    ) {
        (Some(SESSION_INTERFACE), Some("PauseDevice")) => parse_pause_device(msg),
        (Some(PROPERTIES_INTERFACE), Some("PropertiesChanged")) => parse_properties_changed(msg),
        _ => vec![],
    }
}

/// `handle_pause_device`'s message parsing.
fn parse_pause_device(msg: &Message) -> Vec<Event> {
    match msg.body().deserialize::<(u32, u32, String)>() {
        Ok((major, minor, type_)) => vec![Event::PauseDevice {
            major,
            minor,
            type_,
        }],
        Err(e) => {
            log_error!("Could not parse D-Bus response: {}", e);
            vec![]
        }
    }
}

/// `handle_properties_changed`'s message parsing.
fn parse_properties_changed(msg: &Message) -> Vec<Event> {
    let body = msg.body();
    let (interface, changed, invalidated) =
        match body.deserialize::<(String, HashMap<String, Value<'_>>, Vec<String>)>() {
            Ok(args) => args,
            Err(e) => {
                log_error!("Could not parse D-Bus PropertiesChanged: {}", e);
                return vec![];
            }
        };

    if interface != SESSION_INTERFACE {
        // not interesting for us; ignore
        return vec![];
    }

    let mut events = Vec::new();
    if let Some(value) = changed.get("Active") {
        match bool::try_from(value) {
            Ok(value) => events.push(Event::ActiveChanged(value)),
            Err(e) => log_error!("Could not parse D-Bus PropertiesChanged: {}", e),
        }
    }
    for name in invalidated {
        if name == "Active" {
            events.push(Event::ActiveInvalidated);
        }
    }
    events
}

/// Watches the session's signals on a thread until the connection closes.
fn watch(iter: MessageIterator, conn: Connection, shared: Arc<Shared>) {
    for item in iter {
        match item {
            Ok(msg) => {
                for event in parse_signal(&msg) {
                    shared.push(event);
                }
            }
            Err(_) => {
                if conn.is_closed() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    if !shared.stopping.load(Ordering::SeqCst) {
        shared.closed.store(true, Ordering::SeqCst);
        shared.notify();
    }
}

fn signal_rule(path: &str) -> zbus::Result<MatchRule<'static>> {
    Ok(MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(LOGIND)?
        .path(path.to_owned())?
        .build())
}

/// `add_signal_matches`.
fn add_signal_matches(conn: &Connection, path: &str, shared: &Arc<Shared>) -> Result<()> {
    let add = |e: zbus::Error| {
        log_error!("Could not add D-Bus match: {}", e);
        errno_from_error(&e)
    };
    let rule = signal_rule(path).map_err(add)?;
    let iter = MessageIterator::for_match_rule(rule, conn, None).map_err(add)?;
    let (conn, shared) = (conn.clone(), shared.clone());
    std::thread::Builder::new()
        .name("libseat-logind".into())
        .spawn(move || watch(iter, conn, shared))
        .map_err(|e| {
            e.raw_os_error()
                .and_then(Errno::try_from_raw_os_error)
                .unwrap_or(Errno::AGAIN)
        })?;
    Ok(())
}

/// `manager_get_session_path`.
fn manager_get_session_path(conn: &Connection, id: &str) -> Result<String> {
    let msg =
        call_method(conn, LOGIND_PATH, MANAGER_INTERFACE, "GetSession", &id).map_err(|e| {
            log_error!("Could not get session: {}", e);
            errno_from_error(&e)
        })?;
    let path: OwnedObjectPath = msg.body().deserialize().map_err(|e| {
        log_error!("Could not parse D-Bus response: {}", e);
        Errno::BADMSG
    })?;
    Ok(path.as_str().to_owned())
}

/// `manager_get_seat_path`.
fn manager_get_seat_path(conn: &Connection, seat: &str) -> Result<String> {
    let msg = call_method(conn, LOGIND_PATH, MANAGER_INTERFACE, "GetSeat", &seat).map_err(|e| {
        log_error!("Could not get seat: {}", e);
        errno_from_error(&e)
    })?;
    let path: OwnedObjectPath = msg.body().deserialize().map_err(|e| {
        log_error!("Could not parse D-Bus response: {}", e);
        Errno::BADMSG
    })?;
    Ok(path.as_str().to_owned())
}

/// `get_display_session`: the session id to take control of.
fn get_display_session(conn: &Connection, xdg_session_id: Option<&str>) -> Result<String> {
    if let Some(xdg_session_id) = xdg_session_id {
        // This just checks whether the supplied session ID is valid
        manager_get_session_path(conn, xdg_session_id).inspect_err(|e| {
            log_error!("Could not check if session was active: {}", e);
        })?;
        return Ok(xdg_session_id.to_owned());
    }

    // If there's a session active for the current process then just use that
    let pid = std::process::id();
    if let Ok(msg) = call_method(
        conn,
        LOGIND_PATH,
        MANAGER_INTERFACE,
        "GetSessionByPID",
        &pid,
    ) && let Ok(path) = msg.body().deserialize::<OwnedObjectPath>()
        && let Ok(id) = get_property(conn, path.as_str(), SESSION_INTERFACE, "Id")
        && let Ok(id) = String::try_from(id)
    {
        return Ok(id);
    }

    // Find any active sessions for the user if the process isn't part of an
    // active session itself
    let uid = rustix::process::getuid().as_raw();
    let display = (|| {
        let msg = call_method(conn, LOGIND_PATH, MANAGER_INTERFACE, "GetUser", &uid)
            .map_err(|e| errno_from_error(&e))?;
        let user: OwnedObjectPath = msg.body().deserialize().map_err(|_| Errno::BADMSG)?;
        let value = get_property(conn, user.as_str(), USER_INTERFACE, "Display")
            .map_err(|e| errno_from_error(&e))?;
        match struct_property_id(&value) {
            Some(id) if !id.is_empty() => Ok(id),
            _ => Err(Errno::NODATA),
        }
    })();
    display.inspect_err(|e| {
        log_error!("Could not get primary session for user: {}", e);
    })
}

/// `logind_open_seat` on an existing bus connection.
///
/// `xdg_session_id` and `xdg_session_type` are the values of `XDG_SESSION_ID`
/// and `XDG_SESSION_TYPE`.
pub fn open_seat_on_connection(
    listener: SeatListener,
    conn: Connection,
    xdg_session_id: Option<&str>,
    xdg_session_type: Option<&str>,
) -> Result<Libseat> {
    let id = get_display_session(&conn, xdg_session_id)?;

    let path = manager_get_session_path(&conn, &id)?;

    // sd_session_get_seat
    let seat = get_property(&conn, &path, SESSION_INTERFACE, "Seat")
        .map_err(|e| errno_from_error(&e))
        .and_then(|value| {
            struct_property_id(&value)
                .filter(|seat| !seat.is_empty())
                .ok_or(Errno::NODATA)
        })?;

    let seat_path = manager_get_seat_path(&conn, &seat)?;

    let wake = rustix::event::eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
    let shared = Arc::new(Shared {
        queue: Mutex::new(VecDeque::new()),
        wake,
        stopping: AtomicBool::new(false),
        closed: AtomicBool::new(false),
    });

    add_signal_matches(&conn, &path, &shared)
        .inspect_err(|_| shared.stopping.store(true, Ordering::SeqCst))?;

    let backend = Rc::new_cyclic(|self_| BackendLogind {
        conn,
        seat_listener: listener,
        self_: self_.clone(),
        id,
        seat,
        path,
        seat_path,
        active: Cell::new(false),
        initial_setup: Cell::new(false),
        shared: shared.clone(),
        devices: RefCell::new(HashMap::new()),
    });

    // On error the backend drops, which closes the connection and stops the watchers.
    let active = backend.session_get_active()?;
    backend.active.set(active);

    backend.session_take_control()?;

    if let Some(env) = xdg_session_type {
        let _ = backend.session_set_type(env);
    }

    backend.initial_setup.set(true);

    // The first dispatch reports the initial state; make the fd readable so a
    // poll loop calls it.
    shared.notify();
    Ok(Libseat::new(backend))
}

/// `open_seat` of `logind_impl`: connects to the system bus.
pub fn open_seat(listener: SeatListener) -> Result<Libseat> {
    let conn = Connection::system().map_err(|e| errno_from_error(&e))?;
    let xdg_session_id = std::env::var("XDG_SESSION_ID").ok();
    let xdg_session_type = std::env::var("XDG_SESSION_TYPE").ok();

    open_seat_on_connection(
        listener,
        conn,
        xdg_session_id.as_deref(),
        xdg_session_type.as_deref(),
    )
}
