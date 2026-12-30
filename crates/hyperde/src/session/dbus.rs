// HyperDE on the session bus (designed
// anew, docs/ARCHITECTURE.md section 5; the interfaces are hyperde-dbus's,
// docs/SKELETON.md section 4.12): org.hyperde.SessionManager with its
// inhibitor objects, org.freedesktop.ScreenSaver (relayed to the shell's
// org.hyperde.Shell.ScreenShield), org.freedesktop.PowerManagement.Inhibit
// and the inhibitor methods of org.gnome.SessionManager; the shell's
// end-session dialog; the activation environment, the portals and the
// accessibility bus; logind's documented org.freedesktop.login1.Manager on
// the system bus. No code of gnome-session, logind or dbus is used.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.

//! HyperDE on the buses.
//!
//! Two connections to the session bus: the *server* one serves HyperDE's
//! objects and owns its names (its handlers run on zbus's executor thread),
//! the *client* one makes HyperDE's own calls (to the shell, the bus daemon),
//! so that a handler can call out without waiting on its own executor.
//! Inhibitor objects and signals go through a worker thread, never from a
//! handler. Decisions that end the session go to the session's loop as
//! [`Command`]s.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyperde_dbus::compat::gnome_session::{
    self, GnomeSessionInhibitHandler, GnomeSessionInhibitServer,
};
use hyperde_dbus::compat::power_management::{
    self, PowerManagementInhibitHandler, PowerManagementInhibitServer,
};
use hyperde_dbus::compat::screensaver::{self, ScreenSaverHandler, ScreenSaverServer};
use hyperde_dbus::end_session_dialog::{DialogSignal, EndSessionDialogProxyBlocking};
use hyperde_dbus::inhibitor::{self, InhibitorObject};
use hyperde_dbus::screen_shield::ScreenShieldProxyBlocking;
use hyperde_dbus::session_manager::{self, SessionManagerHandler, SessionManagerServer};
use hyperde_dbus::zbus;
use hyperde_dbus::{
    EndSessionAction, InhibitFlags, InhibitorSource, LogoutMode, SESSION_MANAGER_BUS_NAME,
    SESSION_MANAGER_PATH, SHELL_BUS_NAME,
};
use zbus::blocking::Connection;
use zbus::fdo;
use zbus::zvariant::OwnedObjectPath;

use crate::config::Mode;
use crate::session::inhibitors::{Inhibitors, UninhibitError};
use crate::session::wake::Waker;
use crate::{session_info, session_warn};

/// How long HyperDE's own calls may take.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// How long starting a service by name may take (dbus-daemon's own
/// activation timeout is 25 s).
pub const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(30);

/// The well-known names HyperDE asks for on the session bus.
pub const NAMES: [&str; 4] = [
    SESSION_MANAGER_BUS_NAME,
    screensaver::BUS_NAME,
    power_management::BUS_NAME,
    gnome_session::BUS_NAME,
];

/// What the bus asks the session's loop to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Open the shell's end-session dialog for an action.
    Dialog(EndSessionAction),
    /// Carry an action out now (no dialog, or a forced logout).
    Act(EndSessionAction),
    /// The shell's dialog answered.
    DialogAnswer(DialogSignal),
}

/// What the worker thread does on the server connection.
enum Task {
    AddInhibitor(u32, InhibitorObject, mpsc::Sender<()>),
    RemoveInhibitor(u32),
    InhibitedActions(u32),
    HasInhibit(bool),
    Running(bool),
    Active(bool),
}

/// The state HyperDE's handlers share.
pub struct Shared {
    pub mode: Mode,
    pub inhibitors: Mutex<Inhibitors>,
    pub running: AtomicBool,
    /// The shell's unique name while it owns [`SHELL_BUS_NAME`].
    pub shell_owner: Mutex<Option<String>>,
    commands: mpsc::Sender<Command>,
    waker: Waker,
    tasks: Mutex<mpsc::Sender<Task>>,
    client: Connection,
    system: Mutex<Option<Connection>>,
}

impl Shared {
    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
        self.waker.wake();
    }

    fn task(&self, task: Task) {
        let _ = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(task);
    }

    /// Whether a shell is on the bus (it owns [`SHELL_BUS_NAME`]).
    pub fn has_shell(&self) -> bool {
        self.shell_owner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// The process id of a bus client (0 when unknown).
    fn pid_of(&self, caller: Option<&str>) -> u32 {
        let Some(caller) = caller else {
            return 0;
        };
        let Ok(proxy) = zbus::blocking::fdo::DBusProxy::new(&self.client) else {
            return 0;
        };
        let Ok(name) = zbus::names::BusName::try_from(caller) else {
            return 0;
        };
        proxy.get_connection_unix_process_id(name).unwrap_or(0)
    }

    /// Adds an inhibitor from any interface.
    fn inhibit(
        &self,
        caller: Option<String>,
        app_id: String,
        reason: String,
        flags: InhibitFlags,
        source: InhibitorSource,
        toplevel_xid: u32,
    ) -> fdo::Result<u32> {
        let pid = self.pid_of(caller.as_deref());
        let object = InhibitorObject {
            app_id,
            reason,
            flags,
            source,
            pid,
        };
        let (cookie, before, after) = {
            let mut list = self.inhibitors.lock().unwrap_or_else(|e| e.into_inner());
            let before = list.flags();
            // A caller that left the bus while this call was answered gets
            // no inhibitor: nothing would ever remove it (`Inhibitors`).
            let Some(cookie) = list.add(caller.clone(), object.clone(), toplevel_xid) else {
                return Err(fdo::Error::Failed("the caller left the bus".into()));
            };
            (cookie, before, list.flags())
        };
        session_info!(
            "{} inhibits {} (flags {}, {}): {}",
            object.app_id,
            source.as_str(),
            flags.0,
            caller.as_deref().unwrap_or("unknown caller"),
            object.reason
        );
        let (done, wait) = mpsc::channel();
        self.task(Task::AddInhibitor(cookie, object, done));
        // The object exists when the caller gets its cookie (or soon after,
        // should the worker be slow).
        let _ = wait.recv_timeout(Duration::from_secs(2));
        self.flags_changed(before, after);
        Ok(cookie)
    }

    /// Removes an inhibitor at its caller's request.
    fn uninhibit(&self, caller: Option<String>, cookie: u32) -> fdo::Result<()> {
        let (before, after) = {
            let mut list = self.inhibitors.lock().unwrap_or_else(|e| e.into_inner());
            let before = list.flags();
            list.remove(caller.as_deref(), cookie)
                .map_err(|e| match e {
                    UninhibitError::Unknown(_) => fdo::Error::InvalidArgs(e.to_string()),
                    UninhibitError::NotYours(_) => fdo::Error::AccessDenied(e.to_string()),
                })?;
            (before, list.flags())
        };
        self.task(Task::RemoveInhibitor(cookie));
        self.flags_changed(before, after);
        Ok(())
    }

    /// Removes the inhibitors of a caller that left the bus.
    pub fn caller_left(&self, caller: &str) {
        let (removed, before, after) = {
            let mut list = self.inhibitors.lock().unwrap_or_else(|e| e.into_inner());
            let before = list.flags();
            let removed = list.remove_caller(caller);
            (removed, before, list.flags())
        };
        for inhibitor in &removed {
            session_info!(
                "{} left the bus; its inhibitor {} ends",
                caller,
                inhibitor.cookie
            );
            self.task(Task::RemoveInhibitor(inhibitor.cookie));
        }
        if !removed.is_empty() {
            self.flags_changed(before, after);
        }
    }

    fn flags_changed(&self, before: InhibitFlags, after: InhibitFlags) {
        if before != after {
            self.task(Task::InhibitedActions(after.0));
        }
        let suspend_before = before.intersects(InhibitFlags::SUSPEND);
        let suspend_after = after.intersects(InhibitFlags::SUSPEND);
        if suspend_before != suspend_after {
            self.task(Task::HasInhibit(suspend_after));
        }
    }

    /// Sets the `Running` property (and announces it).
    pub fn set_running(&self, running: bool) {
        if self.running.swap(running, Ordering::SeqCst) != running {
            self.task(Task::Running(running));
        }
    }

    /// The inhibitor objects holding back `flags`.
    fn inhibitor_paths(&self, flags: InhibitFlags) -> Vec<OwnedObjectPath> {
        let list = self.inhibitors.lock().unwrap_or_else(|e| e.into_inner());
        list.holding(flags)
            .into_iter()
            .map(|i| inhibitor::path(i.cookie))
            .collect()
    }

    /// The system bus, connected on first use.
    pub fn system(&self) -> fdo::Result<Connection> {
        let mut slot = self.system.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(connection) = slot.as_ref() {
            return Ok(connection.clone());
        }
        let connection = zbus::blocking::connection::Builder::system()
            .and_then(|b| b.method_timeout(Duration::from_secs(25)).build())
            .map_err(|e| fdo::Error::Failed(format!("cannot reach the system bus: {e}")))?;
        *slot = Some(connection.clone());
        Ok(connection)
    }

    /// Whether logind allows an action (`Can*` answers "yes" or
    /// "challenge").
    pub fn logind_can(&self, action: EndSessionAction) -> bool {
        let Ok(system) = self.system() else {
            return false;
        };
        let method = match action {
            EndSessionAction::Logout => return true,
            EndSessionAction::Shutdown => "CanPowerOff",
            EndSessionAction::Reboot => "CanReboot",
            EndSessionAction::Suspend => "CanSuspend",
        };
        logind_call(&system, method, None)
            .ok()
            .and_then(|reply| reply.body().deserialize::<String>().ok())
            .is_some_and(|answer| matches!(answer.as_str(), "yes" | "challenge"))
    }

    /// Asks logind to power off, reboot or suspend (not interactively).
    pub fn logind_act(&self, action: EndSessionAction) -> fdo::Result<()> {
        let method = match action {
            EndSessionAction::Logout => return Ok(()),
            EndSessionAction::Shutdown => "PowerOff",
            EndSessionAction::Reboot => "Reboot",
            EndSessionAction::Suspend => "Suspend",
        };
        let system = self.system()?;
        logind_call(&system, method, Some(false)).map(|_| ())
    }

    /// What a request to end the session or suspend becomes: a dialog, the
    /// action at once, or an error (docs: hyperde-dbus, "The end-session
    /// flow").
    fn request(&self, action: EndSessionAction, mode: LogoutMode) -> fdo::Result<()> {
        // Logging out is always possible; the others need logind's yes.
        if action != EndSessionAction::Logout && !self.logind_can(action) {
            return Err(fdo::Error::AccessDenied(format!(
                "the system does not allow to {}",
                action_verb(action)
            )));
        }
        let held = match action {
            EndSessionAction::Suspend => InhibitFlags::SUSPEND,
            _ => InhibitFlags::LOGOUT,
        };
        let inhibitors = self.inhibitor_paths(held);
        let inhibited = !inhibitors.is_empty();
        if mode == LogoutMode::Force {
            self.send(Command::Act(action));
            return Ok(());
        }
        let wants_dialog = match action {
            EndSessionAction::Logout => mode == LogoutMode::Normal || inhibited,
            EndSessionAction::Shutdown | EndSessionAction::Reboot => true,
            EndSessionAction::Suspend => inhibited,
        };
        if !wants_dialog {
            self.send(Command::Act(action));
            return Ok(());
        }
        if self.has_shell() {
            self.send(Command::Dialog(action));
            return Ok(());
        }
        if inhibited {
            return Err(fdo::Error::Failed(format!(
                "{} is inhibited ({} inhibitor{}) and no shell can ask",
                action_noun(action),
                inhibitors.len(),
                if inhibitors.len() == 1 { "" } else { "s" }
            )));
        }
        self.send(Command::Act(action));
        Ok(())
    }

    /// Opens the shell's end-session dialog.
    pub fn open_dialog(&self, action: EndSessionAction, seconds: u32) -> zbus::Result<()> {
        let held = match action {
            EndSessionAction::Suspend => InhibitFlags::SUSPEND,
            _ => InhibitFlags::LOGOUT,
        };
        let inhibitors = self.inhibitor_paths(held);
        let proxy = EndSessionDialogProxyBlocking::new(&self.client)?;
        proxy.open(action as u32, seconds, &inhibitors)
    }

    /// The shell's screen shield, when a shell is there.
    fn shield(&self) -> fdo::Result<ScreenShieldProxyBlocking<'static>> {
        if !self.has_shell() {
            return Err(fdo::Error::Failed("no shell is running".into()));
        }
        ScreenShieldProxyBlocking::new(&self.client).map_err(fdo::Error::from)
    }

    /// The client connection (HyperDE's own calls).
    pub fn client(&self) -> &Connection {
        &self.client
    }
}

/// Calls a method of logind's manager (`org.freedesktop.login1.Manager`)
/// with no argument or a boolean one.
fn logind_call(
    system: &Connection,
    method: &str,
    interactive: Option<bool>,
) -> fdo::Result<zbus::message::Message> {
    const DESTINATION: Option<&str> = Some("org.freedesktop.login1");
    const PATH: &str = "/org/freedesktop/login1";
    const INTERFACE: Option<&str> = Some("org.freedesktop.login1.Manager");
    let reply = match interactive {
        None => system.call_method(DESTINATION, PATH, INTERFACE, method, &()),
        Some(flag) => system.call_method(DESTINATION, PATH, INTERFACE, method, &(flag,)),
    };
    reply.map_err(fdo::Error::from)
}

/// "power off", "reboot", ...
pub fn action_verb(action: EndSessionAction) -> &'static str {
    match action {
        EndSessionAction::Logout => "log out",
        EndSessionAction::Shutdown => "power off",
        EndSessionAction::Reboot => "reboot",
        EndSessionAction::Suspend => "suspend",
    }
}

/// "logging out", "powering off", ...
pub fn action_noun(action: EndSessionAction) -> &'static str {
    match action {
        EndSessionAction::Logout => "logging out",
        EndSessionAction::Shutdown => "powering off",
        EndSessionAction::Reboot => "rebooting",
        EndSessionAction::Suspend => "suspending",
    }
}

struct SessionManagerImpl(Arc<Shared>);

impl SessionManagerHandler for SessionManagerImpl {
    fn logout(&self, mode: LogoutMode) -> fdo::Result<()> {
        self.0.request(EndSessionAction::Logout, mode)
    }
    fn shutdown(&self) -> fdo::Result<()> {
        self.0
            .request(EndSessionAction::Shutdown, LogoutMode::Normal)
    }
    fn reboot(&self) -> fdo::Result<()> {
        self.0.request(EndSessionAction::Reboot, LogoutMode::Normal)
    }
    fn suspend(&self) -> fdo::Result<()> {
        self.0
            .request(EndSessionAction::Suspend, LogoutMode::Normal)
    }
    fn can_shutdown(&self) -> fdo::Result<bool> {
        Ok(self.0.logind_can(EndSessionAction::Shutdown))
    }
    fn can_reboot(&self) -> fdo::Result<bool> {
        Ok(self.0.logind_can(EndSessionAction::Reboot))
    }
    fn can_suspend(&self) -> fdo::Result<bool> {
        Ok(self.0.logind_can(EndSessionAction::Suspend))
    }
    fn inhibit(
        &self,
        caller: Option<String>,
        app_id: String,
        reason: String,
        flags: InhibitFlags,
    ) -> fdo::Result<u32> {
        self.0.inhibit(
            caller,
            app_id,
            reason,
            flags,
            InhibitorSource::SessionManager,
            0,
        )
    }
    fn uninhibit(&self, caller: Option<String>, cookie: u32) -> fdo::Result<()> {
        self.0.uninhibit(caller, cookie)
    }
    fn is_inhibited(&self, flags: InhibitFlags) -> fdo::Result<bool> {
        Ok(self
            .0
            .inhibitors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_inhibited(flags))
    }
    fn inhibitors(&self) -> fdo::Result<Vec<OwnedObjectPath>> {
        let list = self.0.inhibitors.lock().unwrap_or_else(|e| e.into_inner());
        Ok(list.all().map(|i| inhibitor::path(i.cookie)).collect())
    }
    fn inhibited_actions(&self) -> u32 {
        self.0
            .inhibitors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .flags()
            .0
    }
    fn running(&self) -> bool {
        self.0.running.load(Ordering::SeqCst)
    }
}

struct ScreenSaverImpl(Arc<Shared>);

impl ScreenSaverHandler for ScreenSaverImpl {
    fn inhibit(
        &self,
        caller: Option<String>,
        application_name: String,
        reason_for_inhibit: String,
    ) -> fdo::Result<u32> {
        self.0.inhibit(
            caller,
            application_name,
            reason_for_inhibit,
            InhibitFlags::IDLE,
            InhibitorSource::ScreenSaver,
            0,
        )
    }
    fn uninhibit(&self, caller: Option<String>, cookie: u32) -> fdo::Result<()> {
        self.0.uninhibit(caller, cookie)
    }
    fn lock(&self) -> fdo::Result<()> {
        self.0.shield()?.lock().map_err(fdo::Error::from)
    }
    fn get_active(&self) -> fdo::Result<bool> {
        match self.0.shield() {
            Ok(shield) => shield.get_active().map_err(fdo::Error::from),
            Err(_) => Ok(false),
        }
    }
    fn set_active(&self, active: bool) -> fdo::Result<bool> {
        self.0
            .shield()?
            .set_active(active)
            .map_err(fdo::Error::from)
    }
    fn get_active_time(&self) -> fdo::Result<u32> {
        self.0.shield()?.get_active_time().map_err(fdo::Error::from)
    }
    fn get_session_idle_time(&self) -> fdo::Result<u32> {
        self.0
            .shield()?
            .get_session_idle_time()
            .map_err(fdo::Error::from)
    }
    fn simulate_user_activity(&self) -> fdo::Result<()> {
        self.0
            .shield()?
            .simulate_user_activity()
            .map_err(fdo::Error::from)
    }
}

struct PowerManagementImpl(Arc<Shared>);

impl PowerManagementInhibitHandler for PowerManagementImpl {
    fn inhibit(
        &self,
        caller: Option<String>,
        application: String,
        reason: String,
    ) -> fdo::Result<u32> {
        self.0.inhibit(
            caller,
            application,
            reason,
            InhibitFlags::SUSPEND,
            InhibitorSource::PowerManagement,
            0,
        )
    }
    fn uninhibit(&self, caller: Option<String>, cookie: u32) -> fdo::Result<()> {
        self.0.uninhibit(caller, cookie)
    }
    fn has_inhibit(&self) -> fdo::Result<bool> {
        Ok(self
            .0
            .inhibitors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_inhibited(InhibitFlags::SUSPEND))
    }
}

struct GnomeSessionImpl(Arc<Shared>);

impl GnomeSessionInhibitHandler for GnomeSessionImpl {
    fn inhibit(
        &self,
        caller: Option<String>,
        app_id: String,
        toplevel_xid: u32,
        reason: String,
        flags: InhibitFlags,
    ) -> fdo::Result<u32> {
        self.0.inhibit(
            caller,
            app_id,
            reason,
            flags,
            InhibitorSource::GnomeSession,
            toplevel_xid,
        )
    }
    fn uninhibit(&self, caller: Option<String>, inhibit_cookie: u32) -> fdo::Result<()> {
        self.0.uninhibit(caller, inhibit_cookie)
    }
    fn is_inhibited(&self, flags: InhibitFlags) -> fdo::Result<bool> {
        Ok(self
            .0
            .inhibitors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_inhibited(flags))
    }
}

/// HyperDE on the session bus.
pub struct Bus {
    pub shared: Arc<Shared>,
    server: Connection,
    address: String,
}

impl Bus {
    /// Connects to the bus at `address` and serves HyperDE's objects
    /// ([`Bus::request_names`] then asks for its names). Commands for the session's loop go to `commands`,
    /// with `waker` woken.
    pub fn start(
        address: &str,
        mode: Mode,
        commands: mpsc::Sender<Command>,
        waker: Waker,
    ) -> zbus::Result<Bus> {
        let client = zbus::blocking::connection::Builder::address(address)?
            .method_timeout(CALL_TIMEOUT)
            .build()?;
        let server = zbus::blocking::connection::Builder::address(address)?
            .method_timeout(CALL_TIMEOUT)
            .build()?;
        let (tasks, task_queue) = mpsc::channel();
        let shared = Arc::new(Shared {
            mode,
            inhibitors: Mutex::new(Inhibitors::default()),
            running: AtomicBool::new(false),
            shell_owner: Mutex::new(None),
            commands,
            waker,
            tasks: Mutex::new(tasks),
            client: client.clone(),
            system: Mutex::new(None),
        });
        {
            let objects = server.object_server();
            objects.at(
                SESSION_MANAGER_PATH,
                SessionManagerServer::new(SessionManagerImpl(shared.clone())),
            )?;
            objects.at(
                screensaver::PATH,
                ScreenSaverServer::new(ScreenSaverImpl(shared.clone())),
            )?;
            objects.at(
                screensaver::LEGACY_PATH,
                ScreenSaverServer::new(ScreenSaverImpl(shared.clone())),
            )?;
            objects.at(
                power_management::PATH,
                PowerManagementInhibitServer::new(PowerManagementImpl(shared.clone())),
            )?;
            objects.at(
                gnome_session::PATH,
                GnomeSessionInhibitServer::new(GnomeSessionImpl(shared.clone())),
            )?;
        }
        let worker_connection = server.clone();
        std::thread::Builder::new()
            .name("hyperde-bus-worker".into())
            .spawn(move || run_worker(&worker_connection, task_queue))
            .map_err(|e| zbus::Error::Failure(e.to_string()))?;

        // Who owns the shell's name, now and from now on; callers that leave.
        let dbus = zbus::blocking::fdo::DBusProxy::new(&client)?;
        let owner_changes = dbus.receive_name_owner_changed()?;
        if let Ok(name) = zbus::names::BusName::try_from(SHELL_BUS_NAME)
            && let Ok(owner) = dbus.get_name_owner(name)
        {
            *shared.shell_owner.lock().unwrap_or_else(|e| e.into_inner()) = Some(owner.to_string());
        }
        let owners = shared.clone();
        std::thread::Builder::new()
            .name("hyperde-bus-owners".into())
            .spawn(move || {
                for signal in owner_changes {
                    let Ok(args) = signal.args() else { continue };
                    let name = args.name().to_string();
                    let new_owner = args.new_owner().as_ref().map(|o| o.to_string());
                    if name == SHELL_BUS_NAME {
                        *owners.shell_owner.lock().unwrap_or_else(|e| e.into_inner()) =
                            new_owner.clone();
                    }
                    if name.starts_with(':') && new_owner.is_none() {
                        owners.caller_left(&name);
                    }
                }
            })
            .map_err(|e| zbus::Error::Failure(e.to_string()))?;

        // The shell's dialog answers and screen shield changes, from the
        // shell only.
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .path_namespace("/org/hyperde/Shell")?
            .build();
        let signals = zbus::blocking::MessageIterator::for_match_rule(rule, &client, None)?;
        let listener = shared.clone();
        std::thread::Builder::new()
            .name("hyperde-bus-shell".into())
            .spawn(move || {
                for message in signals {
                    let Ok(message) = message else { continue };
                    let header = message.header();
                    let sender = header.sender().map(|s| s.to_string());
                    let from_shell = {
                        let owner = listener
                            .shell_owner
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        owner.is_some() && *owner == sender
                    };
                    if !from_shell {
                        continue;
                    }
                    let interface = header
                        .interface()
                        .map(|i| i.to_string())
                        .unwrap_or_default();
                    let member = header.member().map(|m| m.to_string()).unwrap_or_default();
                    if interface == hyperde_dbus::END_SESSION_DIALOG_INTERFACE {
                        let signal = match member.as_str() {
                            "ConfirmedLogout" => DialogSignal::ConfirmedLogout,
                            "ConfirmedShutdown" => DialogSignal::ConfirmedShutdown,
                            "ConfirmedReboot" => DialogSignal::ConfirmedReboot,
                            "ConfirmedSuspend" => DialogSignal::ConfirmedSuspend,
                            "Canceled" => DialogSignal::Canceled,
                            "Closed" => DialogSignal::Closed,
                            _ => continue,
                        };
                        listener.send(Command::DialogAnswer(signal));
                    } else if interface == hyperde_dbus::SCREEN_SHIELD_INTERFACE
                        && member == "ActiveChanged"
                        && let Ok(active) = message.body().deserialize::<bool>()
                    {
                        listener.task(Task::Active(active));
                    }
                }
            })
            .map_err(|e| zbus::Error::Failure(e.to_string()))?;

        Ok(Bus {
            shared,
            server,
            address: address.to_owned(),
        })
    }

    /// Asks for HyperDE's names (once every object is served).
    pub fn request_names(&self) {
        for name in NAMES {
            match self
                .server
                .request_name_with_flags(name, zbus::fdo::RequestNameFlags::DoNotQueue.into())
            {
                Ok(_) => session_info!("owns {name} on the session bus"),
                Err(error) => session_warn!("cannot own {name} on the session bus: {error}"),
            }
        }
    }

    /// The bus's address.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The connection HyperDE's objects are served on (background apps add
    /// theirs to it).
    pub fn server(&self) -> &Connection {
        &self.server
    }

    /// `org.freedesktop.DBus.UpdateActivationEnvironment`: services the bus
    /// starts from now on get these variables.
    pub fn update_activation_environment(&self, env: &HashMap<String, String>) -> fdo::Result<()> {
        let proxy = zbus::blocking::fdo::DBusProxy::new(&self.shared.client)?;
        let view: HashMap<&str, &str> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        proxy.update_activation_environment(view)
    }

    /// [`Bus::start_service`] for a service that follows the desktop (the
    /// desktop portal): one already running with another XDG_CURRENT_DESKTOP
    /// (left from an earlier session of the service manager that started it)
    /// is stopped first, so that the bus starts it again with this session's
    /// environment.
    pub fn start_service_for_desktop(&self, name: &'static str, desktop: String) {
        let client = self.shared.client.clone();
        let address = self.address.clone();
        let _ = std::thread::Builder::new()
            .name("hyperde-start-service".into())
            .spawn(move || {
                if let Err(error) = stop_if_other_desktop(&client, name, &desktop) {
                    session_warn!("cannot check {name}'s desktop: {error}");
                }
                start_service_now(&client, &address, name, None);
            });
    }

    /// Asks the bus to start a service by name, in a thread of its own (the
    /// bus may take long to start it); `then` runs after a success.
    pub fn start_service(&self, name: &'static str, then: Option<fn(&Connection)>) {
        let client = self.shared.client.clone();
        let address = self.address.clone();
        let _ = std::thread::Builder::new()
            .name("hyperde-start-service".into())
            .spawn(move || start_service_now(&client, &address, name, then));
    }

    /// Releases HyperDE's names and stops serving.
    pub fn close(self) {
        for name in NAMES {
            let _ = self.server.release_name(name);
        }
    }
}

/// Turns the accessibility bus on (`org.a11y.Status.IsEnabled`), as the
/// script's `accessibility-bus` service did with dbus-send.
pub fn enable_accessibility(client: &Connection) {
    let result = client.call_method(
        Some("org.a11y.Bus"),
        "/org/a11y/bus",
        Some("org.freedesktop.DBus.Properties"),
        "Set",
        &(
            "org.a11y.Status",
            "IsEnabled",
            zbus::zvariant::Value::from(true),
        ),
    );
    match result {
        Ok(_) => session_info!("the accessibility bus is on"),
        Err(error) => session_warn!("cannot turn the accessibility bus on: {error}"),
    }
}

fn run_worker(connection: &Connection, tasks: mpsc::Receiver<Task>) {
    for task in tasks {
        match task {
            Task::AddInhibitor(cookie, object, done) => {
                let path = inhibitor::path(cookie);
                if let Err(error) = connection.object_server().at(path.as_ref(), object) {
                    session_warn!("cannot serve inhibitor {cookie}: {error}");
                }
                let _ = done.send(());
                let _ = session_manager::emit_inhibitor_added(connection, &path.as_ref());
            }
            Task::RemoveInhibitor(cookie) => {
                let path = inhibitor::path(cookie);
                let _ = connection
                    .object_server()
                    .remove::<InhibitorObject, _>(path.as_ref());
                let _ = session_manager::emit_inhibitor_removed(connection, &path.as_ref());
            }
            Task::InhibitedActions(flags) => {
                let _ = session_manager::emit_inhibited_actions_changed(connection, flags);
            }
            Task::HasInhibit(has) => {
                let _ = power_management::emit_has_inhibit_changed(connection, has);
            }
            Task::Running(running) => {
                let _ = session_manager::emit_running_changed(connection, running);
            }
            Task::Active(active) => {
                for path in [screensaver::PATH, screensaver::LEGACY_PATH] {
                    let _ = screensaver::emit_active_changed(connection, path, active);
                }
            }
        }
    }
}

/// Stops the owner of `name` when its XDG_CURRENT_DESKTOP is not `desktop`
/// (SIGTERM, then up to three seconds for the name to go).
fn stop_if_other_desktop(client: &Connection, name: &str, desktop: &str) -> fdo::Result<()> {
    let well_known = zbus::names::WellKnownName::try_from(name)
        .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
    let dbus = zbus::blocking::fdo::DBusProxy::new(client)?;
    if !dbus.name_has_owner(well_known.clone().into())? {
        return Ok(());
    }
    let pid = dbus.get_connection_unix_process_id(well_known.clone().into())?;
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    let theirs = crate::session::env::environ_value(&environ, "XDG_CURRENT_DESKTOP");
    if theirs.as_deref() == Some(desktop) {
        return Ok(());
    }
    session_info!(
        "{name} runs with XDG_CURRENT_DESKTOP {:?}, not {desktop:?}: it starts again",
        theirs.unwrap_or_default()
    );
    let Some(pid) = rustix::process::Pid::from_raw(pid as i32) else {
        return Ok(());
    };
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while dbus.name_has_owner(well_known.clone().into())? {
        if std::time::Instant::now() >= deadline {
            session_warn!("{name} did not end within 3 s");
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Starts a service by name on the bus at `address` unless it runs; `then`
/// runs after a success (the body of [`Bus::start_service`]'s thread).
fn start_service_now(
    client: &Connection,
    address: &str,
    name: &'static str,
    then: Option<fn(&Connection)>,
) {
    let started = (|| -> fdo::Result<()> {
        let well_known = zbus::names::WellKnownName::try_from(name)
            .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
        let dbus = zbus::blocking::fdo::DBusProxy::new(client)?;
        if dbus.name_has_owner(well_known.clone().into())? {
            return Ok(());
        }
        // Starting a service may take longer than HyperDE's own calls may: a
        // connection of its own, with the bus's activation timeout.
        let slow = zbus::blocking::connection::Builder::address(address)?
            .method_timeout(ACTIVATION_TIMEOUT)
            .build()?;
        zbus::blocking::fdo::DBusProxy::new(&slow)?.start_service_by_name(well_known, 0)?;
        Ok(())
    })();
    match started {
        Ok(()) => {
            session_info!("{name} is running");
            if let Some(then) = then {
                then(client);
            }
        }
        Err(error) => session_warn!("cannot start {name}: {error}"),
    }
}
