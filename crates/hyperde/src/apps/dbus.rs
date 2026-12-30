// The D-Bus side of HyperDE's background
// apps (docs/BACKGROUND.md sections 3.5, 3.6, 3.10 and 4): org.hyperde.Apps
// and org.hyperde.AppState served from the model, the signals and calls the
// model queues (sent from a thread of their own, so that the model never waits
// for the bus), the shell's memory dialog, the watchers that spare apps from
// the cap (MPRIS players that play, the Background portal's permission table),
// registrations ending when their connection leaves the bus, and the bus
// monitor (`BecomeMonitor`, allowed for the bus's own user) that thaws a
// frozen app when a method call is addressed to one of its names.
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! HyperDE's background apps on D-Bus.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyperde_dbus::app_state::{self, AppStateHandler, AppStateServer};
use hyperde_dbus::apps::{self as apps_iface, AppEntry, AppsHandler, AppsServer};
use hyperde_dbus::memory_dialog::MemoryDialogProxyBlocking;
use hyperde_dbus::zbus;
use hyperde_dbus::zbus::blocking::{Connection, MessageIterator, connection};
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::names::BusName;
use hyperde_dbus::zbus::zvariant::{OwnedValue, Value};
use hyperde_dbus::{APP_STATE_PATH, APPS_PATH};

use super::{Apps, Bus, DbusActivation, spare};

/// How often MPRIS players are asked whether they play.
const MPRIS_POLL: Duration = Duration::from_secs(2);
/// How often the Background portal's permissions are read.
const BACKGROUND_POLL: Duration = Duration::from_secs(30);
/// The timeout of the watchers' calls (a frozen or hung player must not
/// hold them for D-Bus's 25 s).
const POLL_TIMEOUT: Duration = Duration::from_secs(2);

/// Which bus the side connects its helper connections to (the poller and
/// the monitor).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BusAddress {
    /// The session bus (`DBUS_SESSION_BUS_ADDRESS`).
    Session,
    /// A bus at an address (tests use a private bus).
    Address(String),
}

impl BusAddress {
    fn builder(&self) -> zbus::Result<connection::Builder<'static>> {
        match self {
            BusAddress::Session => connection::Builder::session(),
            BusAddress::Address(address) => connection::Builder::address(address.as_str()),
        }
    }
}

/// `org.hyperde.Apps` and `org.hyperde.AppState` from the model.
#[derive(Clone)]
pub struct AppsService {
    apps: Apps,
}

impl AppsService {
    /// The service of a model.
    pub fn new(apps: Apps) -> AppsService {
        AppsService { apps }
    }
}

impl AppsHandler for AppsService {
    fn launch(
        &self,
        _caller: Option<String>,
        desktop_id: String,
        activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        self.apps.launch(&desktop_id, &activation_token, &options)
    }

    fn launch_command(
        &self,
        _caller: Option<String>,
        command: String,
        activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        self.apps
            .launch_command(&command, &activation_token, &options)
    }

    fn running_apps(&self) -> fdo::Result<Vec<AppEntry>> {
        Ok(self.apps.running_apps())
    }

    fn force_stop(&self, app_id: String) -> fdo::Result<()> {
        self.apps.force_stop(&app_id)
    }

    fn memory_candidates(&self) -> fdo::Result<Vec<AppEntry>> {
        Ok(self.apps.memory_candidates())
    }

    fn background_enabled(&self) -> bool {
        self.apps.background_enabled()
    }
}

impl AppStateHandler for AppsService {
    fn register(
        &self,
        caller: Option<String>,
        app_id: String,
        instance: String,
    ) -> fdo::Result<String> {
        self.apps.register(caller, &app_id, &instance)
    }

    fn push_state(
        &self,
        caller: Option<String>,
        instance: String,
        state: Vec<u8>,
        persist: bool,
    ) -> fdo::Result<()> {
        self.apps.push_state(caller, &instance, &state, persist)
    }

    fn restore(&self, caller: Option<String>, instance: String) -> fdo::Result<Vec<u8>> {
        self.apps.restore(caller, &instance)
    }

    fn disable_sudden_termination(
        &self,
        caller: Option<String>,
        instance: String,
    ) -> fdo::Result<()> {
        self.apps.change_unsaved(caller, &instance, true)
    }

    fn enable_sudden_termination(
        &self,
        caller: Option<String>,
        instance: String,
    ) -> fdo::Result<()> {
        self.apps.change_unsaved(caller, &instance, false)
    }

    fn begin_activity(
        &self,
        caller: Option<String>,
        instance: String,
        reason: String,
    ) -> fdo::Result<u32> {
        self.apps.begin_activity(caller, &instance, &reason)
    }

    fn end_activity(
        &self,
        caller: Option<String>,
        instance: String,
        activity: u32,
    ) -> fdo::Result<()> {
        self.apps.end_activity(caller, &instance, activity)
    }

    fn acknowledge_freezing(
        &self,
        caller: Option<String>,
        instance: String,
        serial: u32,
    ) -> fdo::Result<()> {
        self.apps.acknowledge_freezing(caller, &instance, serial)
    }

    fn thaw(&self, _caller: Option<String>, app_id: String, pid: u32) -> fdo::Result<()> {
        self.apps.thaw(&app_id, pid)
    }
}

/// Adds the two objects to a connection builder (HyperDE's connection,
/// which also owns [`hyperde_dbus::SESSION_MANAGER_BUS_NAME`]).
pub fn serve_at<'a>(
    builder: connection::Builder<'a>,
    apps: &Apps,
) -> zbus::Result<connection::Builder<'a>> {
    builder
        .serve_at(APPS_PATH, AppsServer::new(AppsService::new(apps.clone())))?
        .serve_at(
            APP_STATE_PATH,
            AppStateServer::new(AppsService::new(apps.clone())),
        )
}

enum Command {
    AppsChanged,
    BackgroundEnabled(bool),
    StateRequested(String),
    Freezing(String, u32),
    Thawed(String),
    OpenDialog(Vec<AppEntry>, u32),
    CloseDialog,
    Activate(DbusActivation),
    WatchFrozen(Vec<(String, String)>),
    ResolveCaller(String, String),
    Stop,
}

/// The [`Bus`] of the model: queues for the sender thread.
pub struct DbusBus {
    sender: Mutex<mpsc::Sender<Command>>,
}

impl DbusBus {
    fn send(&self, command: Command) {
        let _ = self
            .sender
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(command);
    }
}

impl Bus for DbusBus {
    fn apps_changed(&self) {
        self.send(Command::AppsChanged);
    }
    fn background_enabled_changed(&self, enabled: bool) {
        self.send(Command::BackgroundEnabled(enabled));
    }
    fn state_requested(&self, instance: &str) {
        self.send(Command::StateRequested(instance.to_owned()));
    }
    fn freezing(&self, instance: &str, serial: u32) {
        self.send(Command::Freezing(instance.to_owned(), serial));
    }
    fn thawed(&self, instance: &str) {
        self.send(Command::Thawed(instance.to_owned()));
    }
    fn open_memory_dialog(&self, candidates: Vec<AppEntry>, serial: u32) {
        self.send(Command::OpenDialog(candidates, serial));
    }
    fn close_memory_dialog(&self) {
        self.send(Command::CloseDialog);
    }
    fn activate_application(&self, request: DbusActivation) {
        self.send(Command::Activate(request));
    }
    fn watch_frozen(&self, names: Vec<(String, String)>) {
        self.send(Command::WatchFrozen(names));
    }
    fn resolve_caller(&self, instance: &str, caller: &str) {
        self.send(Command::ResolveCaller(
            instance.to_owned(),
            caller.to_owned(),
        ));
    }
}

/// The running D-Bus side; dropping it stops the sender thread (the
/// signal listeners end with the connection).
pub struct DbusSide {
    bus: Arc<DbusBus>,
}

impl Drop for DbusSide {
    fn drop(&mut self) {
        self.bus.send(Command::Stop);
    }
}

/// Connects the model to D-Bus: `connection` is HyperDE's connection that
/// serves the objects ([`serve_at`]); `address` is the same bus, for the
/// poller's and the monitor's own connections. Starts the sender thread
/// (signals, the memory dialog, activation, caller lookups, the pollers)
/// and the listeners (connections leaving the bus, the memory dialog's
/// answers), and makes the model send through them.
pub fn attach(
    apps: &Apps,
    connection: &Connection,
    address: BusAddress,
) -> std::io::Result<DbusSide> {
    let (sender, receiver) = mpsc::channel();
    let bus = Arc::new(DbusBus {
        sender: Mutex::new(sender),
    });
    let poller = address
        .builder()
        .and_then(|b| b.method_timeout(POLL_TIMEOUT).build())
        .ok();
    {
        let apps = apps.clone();
        let connection = connection.clone();
        let address = address.clone();
        std::thread::Builder::new()
            .name("hyperde-apps-bus".into())
            .spawn(move || sender_thread(apps, connection, poller, address, receiver))?;
    }
    start_listeners(apps, connection)?;
    apps.set_bus(bus.clone());
    Ok(DbusSide { bus })
}

/// Registrations end when their connection leaves the bus; the memory
/// dialog's answers reach the model.
fn start_listeners(apps: &Apps, connection: &Connection) -> std::io::Result<()> {
    if let Ok(proxy) = zbus::blocking::fdo::DBusProxy::new(connection)
        && let Ok(changes) = proxy.receive_name_owner_changed()
    {
        let apps = apps.clone();
        std::thread::Builder::new()
            .name("hyperde-apps-names".into())
            .spawn(move || {
                for change in changes {
                    let Ok(args) = change.args() else { continue };
                    if args.new_owner().is_none() {
                        apps.bus_name_lost(args.name().as_str());
                    }
                }
            })?;
    }
    if let Ok(dialog) = MemoryDialogProxyBlocking::new(connection) {
        if let Ok(chosen) = dialog.receive_chosen() {
            let apps = apps.clone();
            std::thread::Builder::new()
                .name("hyperde-apps-chosen".into())
                .spawn(move || {
                    for signal in chosen {
                        if let Ok(args) = signal.args() {
                            apps.memory_dialog_chosen(*args.serial(), args.app_id());
                        }
                    }
                })?;
        }
        if let Ok(not_now) = dialog.receive_not_now() {
            let apps = apps.clone();
            std::thread::Builder::new()
                .name("hyperde-apps-notnow".into())
                .spawn(move || {
                    for signal in not_now {
                        if let Ok(args) = signal.args() {
                            apps.memory_dialog_not_now(*args.serial());
                        }
                    }
                })?;
        }
        if let Ok(closed) = dialog.receive_closed() {
            let apps = apps.clone();
            std::thread::Builder::new()
                .name("hyperde-apps-closed".into())
                .spawn(move || {
                    for signal in closed {
                        if let Ok(args) = signal.args() {
                            apps.memory_dialog_closed(*args.serial());
                        }
                    }
                })?;
        }
    }
    Ok(())
}

fn sender_thread(
    apps: Apps,
    connection: Connection,
    poller: Option<Connection>,
    address: BusAddress,
    receiver: mpsc::Receiver<Command>,
) {
    let mut monitor: Option<Connection> = None;
    let mut frozen_names: HashSet<String> = HashSet::new();
    let mut next_mpris = Instant::now();
    let mut next_background = Instant::now();
    loop {
        let now = Instant::now();
        let next = next_mpris.min(next_background);
        let command = match receiver.recv_timeout(next.saturating_duration_since(now)) {
            Ok(command) => Some(command),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match command {
            Some(Command::Stop) => break,
            Some(Command::AppsChanged) => {
                let _ = apps_iface::emit_apps_changed(&connection);
            }
            Some(Command::BackgroundEnabled(enabled)) => {
                let _ = apps_iface::emit_background_enabled_changed(&connection, enabled);
            }
            Some(Command::StateRequested(instance)) => {
                let _ = app_state::emit_state_requested(&connection, &instance);
            }
            Some(Command::Freezing(instance, serial)) => {
                let _ = app_state::emit_freezing(&connection, &instance, serial);
            }
            Some(Command::Thawed(instance)) => {
                let _ = app_state::emit_thawed(&connection, &instance);
            }
            Some(Command::OpenDialog(candidates, serial)) => {
                let opened = poller
                    .as_ref()
                    .and_then(|p| MemoryDialogProxyBlocking::new(p).ok())
                    .map(|proxy| proxy.open(&candidates, serial));
                if !matches!(opened, Some(Ok(()))) {
                    apps.memory_dialog_failed(serial);
                }
            }
            Some(Command::CloseDialog) => {
                if let Some(proxy) = poller
                    .as_ref()
                    .and_then(|p| MemoryDialogProxyBlocking::new(p).ok())
                {
                    let _ = proxy.close();
                }
            }
            Some(Command::Activate(request)) => {
                if let Some(poller) = &poller {
                    activate(poller, &request);
                }
            }
            Some(Command::WatchFrozen(names)) => {
                if let Some(old) = monitor.take() {
                    let _ = old.close();
                }
                frozen_names = names.iter().map(|(n, _)| n.clone()).collect();
                if !names.is_empty()
                    && let Some(poller) = &poller
                {
                    monitor = start_monitor(&apps, poller, &address, &names);
                }
            }
            Some(Command::ResolveCaller(instance, caller)) => {
                if let Some(pid) = poller.as_ref().and_then(|p| caller_pid(p, &caller)) {
                    apps.registration_pid(&instance, pid);
                }
            }
            None => {}
        }
        let now = Instant::now();
        if now >= next_mpris {
            next_mpris = now + MPRIS_POLL;
            if let Some(poller) = &poller {
                apps.set_playing_pids(playing_pids(poller, &frozen_names));
            }
        }
        if now >= next_background {
            next_background = now + BACKGROUND_POLL;
            if let Some(poller) = &poller {
                apps.set_background_allowed(background_allowed(poller));
            }
        }
    }
    if let Some(old) = monitor.take() {
        let _ = old.close();
    }
}

fn caller_pid(connection: &Connection, caller: &str) -> Option<u32> {
    let proxy = zbus::blocking::fdo::DBusProxy::new(connection).ok()?;
    proxy
        .get_connection_unix_process_id(BusName::try_from(caller).ok()?)
        .ok()
}

/// The processes of MPRIS players whose `PlaybackStatus` is `Playing`
/// (players owned by a frozen app are skipped: they cannot answer).
fn playing_pids(connection: &Connection, frozen: &HashSet<String>) -> HashSet<u32> {
    let Ok(proxy) = zbus::blocking::fdo::DBusProxy::new(connection) else {
        return HashSet::new();
    };
    let names: Vec<String> = proxy
        .list_names()
        .map(|n| n.into_iter().map(|n| n.to_string()).collect())
        .unwrap_or_default();
    let mut pids = HashSet::new();
    for name in spare::mpris_names(&names) {
        let Ok(bus_name) = BusName::try_from(name.as_str()) else {
            continue;
        };
        let Ok(owner) = proxy.get_name_owner(bus_name.clone()) else {
            continue;
        };
        if frozen.contains(owner.as_str()) {
            continue;
        }
        let status: Option<String> = connection
            .call_method(
                Some(name.as_str()),
                "/org/mpris/MediaPlayer2",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.mpris.MediaPlayer2.Player", "PlaybackStatus"),
            )
            .ok()
            .and_then(|reply| reply.body().deserialize::<OwnedValue>().ok())
            .and_then(|v| String::try_from(v).ok());
        if status.as_deref() == Some("Playing")
            && let Ok(pid) = proxy.get_connection_unix_process_id(bus_name)
        {
            pids.insert(pid);
        }
    }
    pids
}

/// The app ids the Background portal allows
/// (`org.freedesktop.impl.portal.PermissionStore.Lookup("background",
/// "background")`); none when the store is not running.
fn background_allowed(connection: &Connection) -> Vec<String> {
    connection
        .call_method(
            Some("org.freedesktop.impl.portal.PermissionStore"),
            "/org/freedesktop/impl/portal/PermissionStore",
            Some("org.freedesktop.impl.portal.PermissionStore"),
            "Lookup",
            &("background", "background"),
        )
        .ok()
        .and_then(|reply| {
            reply
                .body()
                .deserialize::<(HashMap<String, Vec<String>>, OwnedValue)>()
                .ok()
        })
        .map(|(permissions, _)| spare::background_allowed(&permissions))
        .unwrap_or_default()
}

/// Activates a `DBusActivatable` entry (org.freedesktop.Application:
/// `Activate`, `Open` with URIs, or `ActivateAction`).
fn activate(connection: &Connection, request: &DbusActivation) {
    let mut platform: HashMap<&str, Value<'_>> = HashMap::new();
    if !request.token.is_empty() {
        platform.insert("activation-token", Value::from(request.token.as_str()));
        platform.insert("desktop-startup-id", Value::from(request.token.as_str()));
    }
    let interface = Some("org.freedesktop.Application");
    let name = Some(request.name.as_str());
    let path = request.path.as_str();
    let _ = match (&request.action, request.uris.is_empty()) {
        (Some(action), _) => connection.call_method(
            name,
            path,
            interface,
            "ActivateAction",
            &(action.as_str(), Vec::<Value<'_>>::new(), platform),
        ),
        (None, false) => {
            connection.call_method(name, path, interface, "Open", &(&request.uris, platform))
        }
        (None, true) => connection.call_method(name, path, interface, "Activate", &(platform,)),
    };
}

/// Starts a monitor connection that watches method calls to the frozen
/// apps' names (each unique name and the well-known names it owns).
fn start_monitor(
    apps: &Apps,
    poller: &Connection,
    address: &BusAddress,
    names: &[(String, String)],
) -> Option<Connection> {
    let proxy = zbus::blocking::fdo::DBusProxy::new(poller).ok()?;
    let owned: Vec<String> = proxy
        .list_names()
        .map(|n| n.into_iter().map(|n| n.to_string()).collect())
        .unwrap_or_default();
    // name -> instance
    let mut targets: HashMap<String, String> = HashMap::new();
    for (unique, instance) in names {
        targets.insert(unique.clone(), instance.clone());
    }
    for name in owned.iter().filter(|n| !n.starts_with(':')) {
        let Ok(bus_name) = BusName::try_from(name.as_str()) else {
            continue;
        };
        if let Ok(owner) = proxy.get_name_owner(bus_name)
            && let Some(instance) = names
                .iter()
                .find(|(u, _)| u == owner.as_str())
                .map(|(_, i)| i.clone())
        {
            targets.insert(name.clone(), instance);
        }
    }
    let rules: Vec<zbus::MatchRule<'static>> = targets
        .keys()
        .filter_map(|name| {
            zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::MethodCall)
                .destination(name.clone())
                .ok()
                .map(|b| b.build().to_owned())
        })
        .collect();
    let connection = address.builder().ok()?.build().ok()?;
    let monitoring = zbus::blocking::fdo::MonitoringProxy::new(&connection).ok()?;
    monitoring.become_monitor(&rules, 0).ok()?;
    let apps = apps.clone();
    let listening = connection.clone();
    std::thread::Builder::new()
        .name("hyperde-apps-monitor".into())
        .spawn(move || {
            for message in MessageIterator::from(&listening) {
                let Ok(message) = message else { break };
                let header = message.header();
                if header.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                if let Some(instance) = header.destination().and_then(|d| targets.get(d.as_str())) {
                    apps.thaw_for_bus_call(instance);
                }
            }
        })
        .ok()?;
    Some(connection)
}
