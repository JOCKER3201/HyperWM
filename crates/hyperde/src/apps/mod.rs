// Background apps (docs/BACKGROUND.md
// sections 3 and 4): launching into leaf cgroups, napping, memory reclaim and
// protection, the PSI monitor, the stop policy (layers 3 to 5), the state
// store and org.hyperde.AppState, force stop, the never-stop list, the
// optional freezer for HyperTK apps ("Freeze background apps"). Android's and
// macOS's behaviour is the model; no code is taken from AOSP.
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.
//
// Every kernel interface (cgroup v2 files, /proc, /proc/pressure,
// /proc/<pid>/oom_score_adj, zram's sysfs statistics) sits behind the roots
// of `KernelRoots`, which tests point at a fake tree under the target
// directory.

//! Background apps.
//!
//! [`Apps`] is HyperDE's model of the running apps. The session creates one
//! ([`Apps::new`]), sets it up ([`Apps::setup`]: the cgroup layout below the
//! delegated root), serves its D-Bus objects ([`dbus::serve`]), feeds it
//! HyperWM's events ([`Apps::handle_event`]) and lets its worker call
//! [`Apps::tick`] once a second ([`Apps::start_worker`]).
//!
//! An app is one leaf cgroup below `<root>/apps/`: one per `Launch`, and
//! one per process tree whose first window maps outside such a leaf. Its
//! windows come from HyperWM; an app is in the background while it has a
//! window and every window of it is in the background state (section 3.1),
//! and only then do napping, the memory limit, the raised OOM score,
//! stopping (layer 3) and freezing apply.

pub mod config;
pub mod dbus;
pub mod desktop;
pub mod kernel;
pub mod launch;
pub mod pipewire;
pub mod settings;
pub mod spare;
pub mod store;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::process::Child;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hyperde_dbus::app_state::INSTANCE_ENV;
use hyperde_dbus::apps::{self as apps_iface, AppEntry};
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::zvariant::OwnedValue;

pub use config::{AppsConfig, KernelRoots};
use kernel::{Cgroup, PressureLevel, ProcFs, ProcessHandle, PsiMonitor, Stall, ZramStats};
use settings::{AppSettings, SettingsSource};

/// How long a thaw waits for the kernel to report the cgroup thawed.
const THAW_WAIT: Duration = Duration::from_millis(500);

/// A window as HyperWM's `j/clients` reports it (the fields HyperDE needs).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientWindow {
    /// The window's address.
    pub address: u64,
    /// The client's process id (0 when unknown).
    pub pid: u32,
    /// The class (Wayland app id, or X11 class).
    pub class: String,
    /// Whether it is an Xwayland window.
    pub xwayland: bool,
}

/// What HyperDE asks of HyperWM (implemented on hyperde-session's
/// [`crate::hyperwm::HyperWm`]).
pub trait Compositor: Send + Sync + 'static {
    /// The windows (`j/clients`).
    fn clients(&self) -> io::Result<Vec<ClientWindow>>;
    /// The close request to a window, never the background (`dispatch
    /// requestclose`: `closewindow` sends a window to the background while
    /// the background state is on, docs/BACKGROUND.md section 3.1).
    fn close_window(&self, address: u64) -> io::Result<()>;
    /// Activates a window, which brings a background window back
    /// (`dispatch focuswindow`).
    fn focus_window(&self, address: u64) -> io::Result<()>;
    /// Holds back (or releases) a frozen client's optional events
    /// (`backgroundfreeze <pid> 1|0`).
    fn background_freeze(&self, pid: u32, frozen: bool) -> io::Result<()>;
}

/// No compositor (before HyperWM runs): every request fails.
pub struct NoCompositor;

impl Compositor for NoCompositor {
    fn clients(&self) -> io::Result<Vec<ClientWindow>> {
        Err(io::Error::from(io::ErrorKind::NotConnected))
    }
    fn close_window(&self, _: u64) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::NotConnected))
    }
    fn focus_window(&self, _: u64) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::NotConnected))
    }
    fn background_freeze(&self, _: u32, _: bool) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::NotConnected))
    }
}

impl Compositor for crate::hyperwm::HyperWm {
    fn clients(&self) -> io::Result<Vec<ClientWindow>> {
        Ok(crate::hyperwm::HyperWm::clients(self)?
            .into_iter()
            .map(|c| ClientWindow {
                address: c.address,
                pid: u32::try_from(c.pid).unwrap_or(0),
                class: if c.class.is_empty() {
                    c.initial_class
                } else {
                    c.class
                },
                xwayland: c.xwayland,
            })
            .collect())
    }
    fn close_window(&self, address: u64) -> io::Result<()> {
        expect_ok(&self.request(&format!("dispatch requestclose address:0x{address:x}"))?)
    }
    fn focus_window(&self, address: u64) -> io::Result<()> {
        expect_ok(&self.request(&format!("dispatch focuswindow address:0x{address:x}"))?)
    }
    fn background_freeze(&self, pid: u32, frozen: bool) -> io::Result<()> {
        crate::hyperwm::HyperWm::background_freeze(self, i32::try_from(pid).unwrap_or(-1), frozen)
    }
}

fn expect_ok(reply: &str) -> io::Result<()> {
    if reply.trim() == "ok" {
        Ok(())
    } else {
        Err(io::Error::other(reply.trim().to_owned()))
    }
}

/// What HyperDE sends over D-Bus. Every method only queues: the D-Bus side
/// ([`dbus::DbusBus`]) sends from its own thread, so that the model never
/// waits for the bus while it holds its lock.
pub trait Bus: Send + Sync + 'static {
    /// `org.hyperde.Apps.AppsChanged`.
    fn apps_changed(&self) {}
    /// `BackgroundEnabled` changed.
    fn background_enabled_changed(&self, _enabled: bool) {}
    /// `org.hyperde.AppState.StateRequested`.
    fn state_requested(&self, _instance: &str) {}
    /// `org.hyperde.AppState.Freezing`.
    fn freezing(&self, _instance: &str, _serial: u32) {}
    /// `org.hyperde.AppState.Thawed`.
    fn thawed(&self, _instance: &str) {}
    /// `org.hyperde.Shell.MemoryDialog.Open` (on failure the D-Bus side
    /// calls [`Apps::memory_dialog_failed`]).
    fn open_memory_dialog(&self, _candidates: Vec<AppEntry>, _serial: u32) {}
    /// `org.hyperde.Shell.MemoryDialog.Close`.
    fn close_memory_dialog(&self) {}
    /// Activates a `DBusActivatable` entry over `org.freedesktop.Application`.
    fn activate_application(&self, _request: DbusActivation) {}
    /// The unique bus names of the frozen apps, whose method calls the bus
    /// monitor watches (empty: no monitor).
    fn watch_frozen(&self, _names: Vec<(String, String)>) {}
    /// Resolves a registration's caller to its process id (the D-Bus side
    /// calls [`Apps::registration_pid`]).
    fn resolve_caller(&self, _instance: &str, _caller: &str) {}
}

/// No bus (tests of the model, and before the bus connection exists).
pub struct NoBus;

impl Bus for NoBus {}

/// A request to activate a `DBusActivatable` entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DbusActivation {
    /// The bus name (the app id).
    pub name: String,
    /// The object path.
    pub path: String,
    /// A desktop action id (`ActivateAction`), or `None`.
    pub action: Option<String>,
    /// URIs to open (`Open`), empty for `Activate`.
    pub uris: Vec<String>,
    /// The activation token (`activation-token` and `desktop-startup-id`
    /// in the platform data).
    pub token: String,
}

/// Where a session process lives (docs/BACKGROUND.md section 3.6, layer 2:
/// HyperDE, the compositor and the shell are protected).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionRole {
    /// HyperDE and its services (`<root>/session`).
    Session,
    /// HyperWM with the embedded shell (`<root>/compositor`).
    Compositor,
}

/// How far ending the session got with the apps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EndProgress {
    /// Apps still running.
    pub remaining: usize,
}

/// A window of an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    pid: u32,
    background: bool,
    freezable: bool,
}

/// The freezer's state of an app (section 3.10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Freeze {
    /// Running.
    Running,
    /// `Freezing` sent; waiting for the acknowledgement.
    Pending { serial: u32, deadline: Instant },
    /// No acknowledgement in time: left napped until a window comes back.
    Declined,
    /// Frozen.
    Frozen,
}

/// A stop in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopPhase {
    /// Close requests sent; SIGTERM at the deadline.
    Closing,
    /// SIGTERM sent; `cgroup.kill` at the deadline.
    Terminating,
    /// Killed; waiting for the processes to go.
    Killed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stop {
    phase: StopPhase,
    deadline: Instant,
}

/// One app.
#[derive(Debug)]
struct App {
    app_id: String,
    desktop_id: Option<String>,
    /// Its instance token (a HyperTK app's registration, or one HyperDE
    /// made).
    instance: String,
    cgroup: Option<Cgroup>,
    main_pid: Option<u32>,
    /// The main process, bound to it when it was started or adopted (a
    /// pidfd), so that a later process with its number never counts as the
    /// app's.
    main_handle: Option<ProcessHandle>,
    /// The main process was already gone when it was to be opened.
    main_gone: bool,
    /// The app id is a guess from the command line until a window maps.
    provisional_id: bool,
    windows: BTreeMap<u64, Window>,
    /// The registration (instance token) of a HyperTK app.
    registration: Option<String>,
    automatic_termination: bool,
    start_again_new: bool,
    napped: bool,
    capped: bool,
    memory_high: bool,
    memory_low: u64,
    oom_saved: HashMap<u32, i32>,
    background_since: Option<Instant>,
    last_used: Instant,
    freeze: Freeze,
    refreeze_at: Option<Instant>,
    stop: Option<Stop>,
    spared: bool,
    never_stop: bool,
}

impl App {
    fn new(app_id: String, cgroup: Option<Cgroup>, now: Instant) -> App {
        App {
            app_id,
            desktop_id: None,
            instance: store::new_token(),
            cgroup,
            main_pid: None,
            main_handle: None,
            main_gone: false,
            provisional_id: false,
            windows: BTreeMap::new(),
            registration: None,
            automatic_termination: true,
            start_again_new: false,
            napped: false,
            capped: false,
            memory_high: false,
            memory_low: 0,
            oom_saved: HashMap::new(),
            background_since: None,
            last_used: now,
            freeze: Freeze::Running,
            refreeze_at: None,
            stop: None,
            spared: false,
            never_stop: false,
        }
    }

    /// In the background: it has a window and every window is in the
    /// background state.
    fn background(&self) -> bool {
        !self.windows.is_empty() && self.windows.values().all(|w| w.background)
    }

    fn freezable(&self) -> bool {
        !self.windows.is_empty() && self.windows.values().all(|w| w.freezable)
    }

    fn window_pids(&self) -> Vec<u32> {
        let mut pids: Vec<u32> = self
            .windows
            .values()
            .map(|w| w.pid)
            .filter(|p| *p != 0)
            .collect();
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    /// Records `pid` as the main process with the handle opened for it
    /// (`None`: it was gone already).
    fn set_main(&mut self, pid: u32, handle: Option<ProcessHandle>) {
        self.main_pid = Some(pid);
        self.main_gone = handle.is_none();
        self.main_handle = handle;
    }
}

/// A HyperTK app instance registered on `org.hyperde.AppState`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Registration {
    app_id: String,
    bus_name: Option<String>,
    pid: Option<u32>,
    unsaved: u32,
    activities: BTreeMap<u32, String>,
    next_activity: u32,
}

/// An app the system stopped (layer 3): its state is kept, and starting it
/// again passes its token.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stopped {
    instance: String,
    desktop_id: Option<String>,
}

/// The open memory dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dialog {
    serial: u32,
    answered: bool,
}

/// Inputs that spare an app from the cap (section 3.5), fed by watchers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpareInputs {
    /// Processes of MPRIS players whose `PlaybackStatus` is `Playing`.
    pub playing_pids: HashSet<u32>,
    /// Processes with a PipeWire node of their own (also a camera or
    /// screen-sharing stream).
    pub pipewire_pids: HashSet<u32>,
    /// Processes holding an idle or suspend inhibitor.
    pub inhibitor_pids: HashSet<u32>,
    /// App ids the Background portal allows to run in the background.
    pub background_allowed: HashSet<String>,
}

struct Layout {
    root: Option<Cgroup>,
    apps: Option<Cgroup>,
    session: Option<Cgroup>,
    compositor: Option<Cgroup>,
}

struct State {
    config: AppsConfig,
    proc: ProcFs,
    zram: ZramStats,
    store: store::StateStore,
    layout: Layout,
    apps: BTreeMap<u64, App>,
    next_app: u64,
    registrations: HashMap<String, Registration>,
    stopped: BTreeMap<String, Stopped>,
    children: Vec<Child>,
    background_enabled: bool,
    settings: AppSettings,
    spare: SpareInputs,
    psi: PsiMonitor,
    stall: Stall,
    level: PressureLevel,
    dialog: Option<Dialog>,
    dialog_serial: u32,
    dialog_cooldown: Option<(Instant, Stall)>,
    freeze_serial: u32,
    protected_pids: HashSet<u32>,
    ending: bool,
    clock_base: (Instant, u64),
    pid_namespace: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    compositor: Mutex<Arc<dyn Compositor>>,
    bus: Mutex<Arc<dyn Bus>>,
    settings: Box<dyn SettingsSource>,
    stop_worker: Mutex<bool>,
}

/// HyperDE's background apps. Cheap to clone; every clone is the same
/// model.
#[derive(Clone)]
pub struct Apps {
    shared: Arc<Shared>,
}

fn monotonic_us() -> u64 {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    u64::try_from(ts.tv_sec).unwrap_or(0) * 1_000_000
        + u64::try_from(ts.tv_nsec).unwrap_or(0) / 1000
}

fn not_found(what: &str) -> fdo::Error {
    fdo::Error::InvalidArgs(format!("no such app: {what}"))
}

impl Apps {
    /// A model with its configuration and settings source; nothing touches
    /// the kernel until [`Apps::setup`].
    pub fn new(config: AppsConfig, settings: impl SettingsSource) -> Apps {
        let settings: Box<dyn SettingsSource> = Box::new(settings);
        let now = Instant::now();
        let proc = ProcFs::new(&config.roots.proc_root);
        let state = State {
            zram: ZramStats::new(&config.roots.sys_root),
            store: store::StateStore::new(&config.runtime_dir, &config.state_home),
            pid_namespace: proc.self_pid_namespace(),
            proc,
            layout: Layout {
                root: None,
                apps: None,
                session: None,
                compositor: None,
            },
            apps: BTreeMap::new(),
            next_app: 1,
            registrations: HashMap::new(),
            stopped: BTreeMap::new(),
            children: Vec::new(),
            background_enabled: false,
            settings: settings.settings(),
            spare: SpareInputs::default(),
            psi: PsiMonitor::new(),
            stall: Stall::default(),
            level: PressureLevel::None,
            dialog: None,
            dialog_serial: 0,
            dialog_cooldown: None,
            freeze_serial: 0,
            protected_pids: HashSet::from([std::process::id()]),
            ending: false,
            clock_base: (now, monotonic_us()),
            config,
        };
        Apps {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                wake: Condvar::new(),
                compositor: Mutex::new(Arc::new(NoCompositor)),
                bus: Mutex::new(Arc::new(NoBus)),
                settings,
                stop_worker: Mutex::new(false),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn compositor(&self) -> Arc<dyn Compositor> {
        self.shared
            .compositor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn bus(&self) -> Arc<dyn Bus> {
        self.shared
            .bus
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Connects HyperWM (when its instance is up; again after a restart).
    pub fn set_compositor(&self, compositor: Arc<dyn Compositor>) {
        *self
            .shared
            .compositor
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = compositor;
    }

    /// Connects the D-Bus side.
    pub fn set_bus(&self, bus: Arc<dyn Bus>) {
        *self.shared.bus.lock().unwrap_or_else(|e| e.into_inner()) = bus;
    }

    /// Sets up the cgroup layout below the delegated root (docs/BACKGROUND.md
    /// section 7, "Expected constraints"): the root is the configured one
    /// or HyperDE's own cgroup; its processes move to the leaf `session`
    /// (the root holds none once controllers are enabled below it), the
    /// controllers cpu, io and memory are enabled for its children, and
    /// `apps/` gets them too. Without a writable delegated root, apps run
    /// without cgroups: they are still tracked by process, napping and
    /// memory control do not apply, and stopping signals the processes.
    pub fn setup(&self) -> io::Result<()> {
        let mut state = self.lock();
        let roots = state.config.roots.clone();
        let relative = match state.config.cgroup_root.clone() {
            Some(path) => path,
            None => state.proc.self_cgroup().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "no cgroup v2 membership")
            })?,
        };
        let root = Cgroup::new(
            roots
                .cgroup_mount
                .join(relative.strip_prefix("/").unwrap_or(&relative)),
        );
        if !root.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the delegated cgroup does not exist",
            ));
        }
        let session = root.child("session");
        session.create()?;
        let compositor = root.child("compositor");
        compositor.create()?;
        // The root's processes (HyperDE, and whatever started it there)
        // move to the session's leaf.
        for pid in root.procs() {
            let _ = session.move_process(pid);
        }
        // A fake tree keeps the written ids; the kernel empties the file.
        if !root.procs().is_empty() && root.read("cgroup.events").is_err() {
            let _ = root.write("cgroup.procs", "");
        }
        root.enable_controllers();
        let apps = root.child("apps");
        apps.create()?;
        apps.enable_controllers();
        let _ = session.set_memory_low(Some(state.config.memory_low_session));
        let _ = compositor.set_memory_low(Some(state.config.memory_low_compositor));
        state.layout = Layout {
            root: Some(root),
            apps: Some(apps),
            session: Some(session),
            compositor: Some(compositor),
        };
        Ok(())
    }

    /// Sets the delegated root that [`Apps::setup`] uses, for a delegation
    /// that arrives after the apps were made (docs/BACKGROUND.md section 7:
    /// the session does not wait for the privileged helper).
    pub fn set_cgroup_root(&self, path: PathBuf) {
        self.lock().config.cgroup_root = Some(path);
    }

    /// The delegated root, once set up.
    pub fn cgroup_root(&self) -> Option<PathBuf> {
        self.lock()
            .layout
            .root
            .as_ref()
            .map(|c| c.path().to_owned())
    }

    /// Places a session process (the compositor HyperDE started, or one of
    /// its services) in its protected leaf, and marks it protected: its
    /// windows never make it an app.
    pub fn place_session_process(&self, pid: u32, role: SessionRole) -> io::Result<()> {
        let mut state = self.lock();
        state.protected_pids.insert(pid);
        let leaf = match role {
            SessionRole::Session => state.layout.session.clone(),
            SessionRole::Compositor => state.layout.compositor.clone(),
        };
        match leaf {
            Some(leaf) => leaf.move_process(pid),
            None => Ok(()),
        }
    }

    /// Whether the background state is on (zram is up); set by the zram
    /// side of the session as zram comes and goes (docs/BACKGROUND.md
    /// section 3.9).
    pub fn set_background_enabled(&self, enabled: bool) {
        let changed = {
            let mut state = self.lock();
            std::mem::replace(&mut state.background_enabled, enabled) != enabled
        };
        if changed {
            self.bus().background_enabled_changed(enabled);
        }
    }

    /// Whether the background state is on.
    pub fn background_enabled(&self) -> bool {
        self.lock().background_enabled
    }

    /// The processes holding idle or suspend inhibitors (HyperDE answers the
    /// inhibitor interfaces; section 3.5 spares their apps from the cap).
    pub fn set_inhibitor_pids(&self, pids: impl IntoIterator<Item = u32>) {
        self.lock().spare.inhibitor_pids = pids.into_iter().collect();
    }

    /// The processes of MPRIS players that are playing.
    pub fn set_playing_pids(&self, pids: impl IntoIterator<Item = u32>) {
        self.lock().spare.playing_pids = pids.into_iter().collect();
    }

    /// The processes with a PipeWire node of their own.
    pub fn set_pipewire_pids(&self, pids: impl IntoIterator<Item = u32>) {
        self.lock().spare.pipewire_pids = pids.into_iter().collect();
    }

    /// The app ids the Background portal allows.
    pub fn set_background_allowed(&self, app_ids: impl IntoIterator<Item = String>) {
        self.lock().spare.background_allowed = app_ids.into_iter().collect();
    }

    /// The clock value of an instant in `CLOCK_MONOTONIC` microseconds.
    fn monotonic_of(state: &State, at: Instant) -> u64 {
        let (base, base_us) = state.clock_base;
        match at.checked_duration_since(base) {
            Some(d) => base_us + d.as_micros() as u64,
            None => base_us.saturating_sub(base.duration_since(at).as_micros() as u64),
        }
    }

    // ---- launching ------------------------------------------------------

    /// Creates the leaf cgroup of a new app (`None` without cgroups).
    fn new_leaf(state: &mut State, app_id: &str) -> Option<Cgroup> {
        let apps = state.layout.apps.clone()?;
        let id = state.next_app;
        let leaf = apps.child(&format!("{}-{id}", launch::cgroup_name(app_id)));
        if leaf.create().is_err() {
            return None;
        }
        // Layer 5: the OOM killer takes the whole app.
        let _ = leaf.set_oom_group(true);
        Some(leaf)
    }

    fn insert_app(state: &mut State, app: App) -> u64 {
        let id = state.next_app;
        state.next_app += 1;
        state.apps.insert(id, app);
        id
    }

    /// Starts one command line as a new app.
    fn spawn_app(
        &self,
        state: &mut State,
        app_id: &str,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        working_directory: Option<PathBuf>,
    ) -> io::Result<(u64, u32)> {
        let leaf = Self::new_leaf(state, app_id);
        let spec = launch::Spawn {
            argv,
            env,
            working_directory,
            cgroup_procs: leaf.as_ref().map(|l| l.path().join("cgroup.procs")),
            reset_oom_score_adj: Some(state.config.roots.proc_root.clone()),
        };
        let child = match launch::spawn(&spec) {
            Ok(child) => child,
            Err(e) => {
                if let Some(leaf) = &leaf {
                    let _ = leaf.remove();
                }
                return Err(e);
            }
        };
        let pid = child.id();
        let mut app = App::new(app_id.to_owned(), leaf, Instant::now());
        // Opened while the child is HyperDE's and not reaped: the number is
        // its own.
        app.set_main(pid, ProcessHandle::open(pid));
        state.children.push(child);
        let id = Self::insert_app(state, app);
        Ok((id, pid))
    }

    /// `Launch` (docs/BACKGROUND.md section 4): starts the app of a desktop
    /// entry in a leaf cgroup of its own, or brings its background windows
    /// back (returns 0). A `DBusActivatable` entry is activated over
    /// `org.freedesktop.Application` (returns 0; its process gets its leaf
    /// when its first window maps).
    pub fn launch(
        &self,
        desktop_id: &str,
        activation_token: &str,
        options: &HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        let action = apps_iface::option_str(options, "action").filter(|a| !a.is_empty());
        let uris = apps_iface::option_strs(options, "uris");
        let new_window = apps_iface::option_bool(options, "new_window");
        let extra_env = launch::parse_env(&apps_iface::option_strs(options, "environment"));
        let working_directory = apps_iface::option_str(options, "working_directory")
            .filter(|w| !w.is_empty())
            .map(PathBuf::from);

        let data_dirs = self.lock().config.data_dirs.clone();
        let entry = desktop::load(&data_dirs, desktop_id)
            .ok_or_else(|| fdo::Error::FileNotFound(format!("no desktop entry {desktop_id}")))?;
        let app_id = entry.app_id().to_owned();

        // Starting again brings background windows back (section 3.2).
        if action.is_none() && !new_window && !entry.start_again_new && self.bring_back(&entry) {
            return Ok(0);
        }

        let mut state = self.lock();
        // A HyperTK app the system stopped, or one with a state kept across
        // a reboot, gets its token back.
        let instance = match state.stopped.remove(&app_id) {
            Some(stopped) => Some(stopped.instance),
            None => {
                let running = state.apps.values().any(|a| a.app_id == app_id);
                if running {
                    None
                } else {
                    state.store.latest_persistent(&app_id)
                }
            }
        };

        if entry.dbus_activatable {
            drop(state);
            let (name, path) = desktop::dbus_name_and_path(&entry);
            self.bus().activate_application(DbusActivation {
                name,
                path,
                action,
                uris,
                token: activation_token.to_owned(),
            });
            self.bus().apps_changed();
            return Ok(0);
        }

        let exec = match &action {
            Some(action) => entry.actions.get(action).cloned().ok_or_else(|| {
                fdo::Error::InvalidArgs(format!("{desktop_id} has no action {action}"))
            })?,
            None => entry
                .exec
                .clone()
                .ok_or_else(|| fdo::Error::InvalidArgs(format!("{desktop_id} has no Exec line")))?,
        };
        let commands = desktop::expand_exec(&entry, &exec, &uris)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("{desktop_id}: malformed Exec line")))?;
        let mut env = launch::activation_env(activation_token);
        env.extend(extra_env);
        if let Some(instance) = &instance {
            env.push((INSTANCE_ENV.to_owned(), instance.clone()));
        }
        let working_directory = working_directory.or_else(|| entry.working_directory.clone());

        let mut first = None;
        for mut argv in commands {
            if entry.terminal {
                let mut wrapped = state.config.terminal.clone();
                wrapped.append(&mut argv);
                argv = wrapped;
            }
            let (id, pid) = self
                .spawn_app(
                    &mut state,
                    &app_id,
                    argv,
                    env.clone(),
                    working_directory.clone(),
                )
                .map_err(|e| fdo::Error::SpawnFailed(format!("{desktop_id}: {e}")))?;
            if let Some(app) = state.apps.get_mut(&id) {
                app.desktop_id = Some(entry.id.clone());
                app.automatic_termination = entry.automatic_termination;
                app.start_again_new = entry.start_again_new;
                if let Some(instance) = &instance {
                    app.instance = instance.clone();
                }
            }
            first.get_or_insert(pid);
        }
        drop(state);
        self.bus().apps_changed();
        Ok(first.unwrap_or(0))
    }

    /// Brings a running app's background windows back: lifts its cap,
    /// thaws it, and activates its windows. `false` when no instance of it
    /// has a background window.
    fn bring_back(&self, entry: &desktop::DesktopEntry) -> bool {
        let app_id = entry.app_id();
        let wm_class = entry.startup_wm_class.as_deref();
        let windows: Vec<u64> = {
            let mut state = self.lock();
            let ids: Vec<u64> = state
                .apps
                .iter()
                .filter(|(_, a)| {
                    a.stop.is_none()
                        && (a.desktop_id.as_deref() == Some(entry.id.as_str())
                            || a.app_id == app_id
                            || wm_class.is_some_and(|c| a.app_id == c))
                        && a.windows.values().any(|w| w.background)
                })
                .map(|(id, _)| *id)
                .collect();
            if ids.is_empty() {
                return false;
            }
            let now = Instant::now();
            let mut windows = Vec::new();
            for id in ids {
                self.thaw_app(&mut state, id, now);
                let state = &mut *state;
                if let Some(app) = state.apps.get_mut(&id) {
                    Self::apply_nap(&state.config, app, false, false);
                    app.last_used = now;
                    windows.extend(
                        app.windows
                            .iter()
                            .filter(|(_, w)| w.background)
                            .map(|(a, _)| *a),
                    );
                }
            }
            windows
        };
        let compositor = self.compositor();
        for address in windows {
            let _ = compositor.focus_window(address);
        }
        true
    }

    /// `LaunchCommand`: runs a command line as HyperWM's `exec` does
    /// (`/bin/sh -c`) in a leaf cgroup of its own.
    pub fn launch_command(
        &self,
        command: &str,
        activation_token: &str,
        options: &HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        if command.trim().is_empty() {
            return Err(fdo::Error::InvalidArgs("empty command".into()));
        }
        let given_id = apps_iface::option_str(options, "app_id").filter(|a| !a.is_empty());
        let app_id = given_id
            .clone()
            .unwrap_or_else(|| launch::command_app_id(command));
        let mut env = launch::activation_env(activation_token);
        env.extend(launch::parse_env(&apps_iface::option_strs(
            options,
            "environment",
        )));
        let working_directory = apps_iface::option_str(options, "working_directory")
            .filter(|w| !w.is_empty())
            .map(PathBuf::from);
        let argv = vec!["/bin/sh".to_owned(), "-c".to_owned(), command.to_owned()];
        let pid = {
            let mut state = self.lock();
            let (id, pid) = self
                .spawn_app(&mut state, &app_id, argv, env, working_directory)
                .map_err(|e| fdo::Error::SpawnFailed(format!("{command}: {e}")))?;
            if let Some(app) = state.apps.get_mut(&id) {
                app.provisional_id = given_id.is_none();
            }
            pid
        };
        self.bus().apps_changed();
        Ok(pid)
    }

    // ---- windows ----------------------------------------------------------

    /// The processes of an app: its cgroup's, or its main process tree.
    fn app_pids(state: &State, app: &App) -> Vec<u32> {
        match &app.cgroup {
            Some(cgroup) => cgroup.procs(),
            None => match app.main_pid {
                Some(pid) if Self::main_alive(state, app) => state.proc.tree(pid),
                _ => Vec::new(),
            },
        }
    }

    /// Whether the app's main process still runs: through the handle bound
    /// to the process HyperDE started or adopted, so that a later process
    /// with its number never counts as the app's (by its procfs entry alone
    /// where the handle holds only the number).
    fn main_alive(state: &State, app: &App) -> bool {
        let Some(pid) = app.main_pid else {
            return false;
        };
        if app.main_gone {
            return false;
        }
        match &app.main_handle {
            Some(handle) if handle.bound() => handle.alive() && state.proc.exists(pid),
            _ => state.proc.exists(pid),
        }
    }

    /// The app's processes as handles bound to them. Every listed process is
    /// opened first and must still be listed afterwards (in the cgroup's
    /// `cgroup.procs`, or in the tree of the still running main process), so
    /// that a number that went to another process in between is never
    /// signalled.
    fn app_handles(state: &State, app: &App) -> Vec<ProcessHandle> {
        let handles: Vec<ProcessHandle> = Self::app_pids(state, app)
            .into_iter()
            .filter_map(ProcessHandle::open)
            .collect();
        if handles.is_empty() {
            return handles;
        }
        let still: HashSet<u32> = Self::app_pids(state, app).into_iter().collect();
        handles
            .into_iter()
            .filter(|h| still.contains(&h.pid()))
            .collect()
    }

    /// Sends `signal` to the app's processes (see [`Apps::app_handles`]).
    fn signal_app(state: &State, app: &App, signal: rustix::process::Signal) {
        for handle in Self::app_handles(state, app) {
            let _ = handle.signal(signal);
        }
    }

    /// The app a registration from process `pid` belongs to: the app whose
    /// main process or window process made it. docs/BACKGROUND.md sections
    /// 3.4 and 3.6 let the system stop only apps built with HyperTK, so a
    /// HyperTK process that merely runs inside another program's app (one
    /// started from a terminal) does not make that app a HyperTK app; its own
    /// first window makes it an app of its own.
    fn app_of_registrant(state: &State, pid: u32) -> Option<u64> {
        state
            .apps
            .iter()
            .find(|(_, a)| {
                (a.main_pid == Some(pid) && Self::main_alive(state, a))
                    || a.windows.values().any(|w| w.pid == pid)
            })
            .map(|(id, _)| *id)
    }

    fn app_of_pid(state: &State, pid: u32) -> Option<u64> {
        // An app's main process, or a process with windows, names it.
        if let Some((id, _)) = state.apps.iter().find(|(_, a)| {
            (a.main_pid == Some(pid) && Self::main_alive(state, a))
                || a.windows.values().any(|w| w.pid == pid)
        }) {
            return Some(*id);
        }
        // Then cgroup membership.
        if let (Some(apps), Some(path)) = (&state.layout.apps, state.proc.cgroup_of(pid)) {
            let mount = &state.config.roots.cgroup_mount;
            let full = mount.join(path.strip_prefix("/").unwrap_or(&path));
            if full.parent() == Some(apps.path())
                && let Some((id, _)) = state
                    .apps
                    .iter()
                    .find(|(_, a)| a.cgroup.as_ref().is_some_and(|c| c.path() == full))
            {
                return Some(*id);
            }
        }
        state
            .apps
            .iter()
            .find(|(_, a)| Self::app_pids(state, a).contains(&pid))
            .map(|(id, _)| *id)
    }

    /// Attaches a window to its app, making the app when the process is not
    /// in one yet (docs/BACKGROUND.md section 4: the process tree moves into
    /// a leaf of its own when its first window maps).
    fn attach_window(
        &self,
        state: &mut State,
        address: u64,
        pid: u32,
        class: &str,
        now: Instant,
    ) -> Option<u64> {
        if let Some(id) = state
            .apps
            .iter()
            .find(|(_, a)| a.windows.contains_key(&address))
            .map(|(id, _)| *id)
        {
            return Some(id);
        }
        if pid == 0 || state.protected_pids.contains(&pid) {
            return None;
        }
        // Processes in another pid namespace (Flatpak) do not map (section 4).
        if let (Some(ours), Some(theirs)) = (&state.pid_namespace, state.proc.pid_namespace(pid))
            && *ours != theirs
        {
            return None;
        }
        // A process that already has windows stays with its app.
        if let Some(id) = state
            .apps
            .iter()
            .find(|(_, a)| a.windows.values().any(|w| w.pid == pid))
            .map(|(id, _)| *id)
        {
            return Self::add_window(state, id, address, pid, class, now);
        }
        let existing = Self::app_of_pid(state, pid);
        let id = match existing {
            // A new process with windows inside an app whose windows come
            // from another process (a program started from a terminal):
            // its tree becomes an app of its own.
            Some(id)
                if {
                    let app = &state.apps[&id];
                    !app.windows.is_empty()
                        && app.main_pid != Some(pid)
                        && !app.windows.values().any(|w| w.pid == pid)
                } =>
            {
                self.adopt_tree(state, pid, class, now)?
            }
            Some(id) => id,
            None => self.adopt_tree(state, pid, class, now)?,
        };
        Self::add_window(state, id, address, pid, class, now)
    }

    fn add_window(
        state: &mut State,
        id: u64,
        address: u64,
        pid: u32,
        class: &str,
        now: Instant,
    ) -> Option<u64> {
        let app = state.apps.get_mut(&id)?;
        if app.provisional_id && !class.is_empty() {
            app.app_id = class.to_owned();
            app.provisional_id = false;
        }
        app.windows.insert(
            address,
            Window {
                pid,
                background: false,
                freezable: false,
            },
        );
        app.last_used = now;
        // A registration made by this window's process or by the app's main
        // process links to it (`app_of_registrant`), never one of another
        // process that only runs in its cgroup.
        let main = state.apps[&id]
            .main_pid
            .filter(|_| Self::main_alive(state, &state.apps[&id]));
        let linked = state
            .registrations
            .iter()
            .find(|(_, r)| r.pid.is_some_and(|p| p == pid || Some(p) == main))
            .map(|(instance, _)| instance.clone());
        if let Some(instance) = linked
            && let Some(app) = state.apps.get_mut(&id)
            && app.registration.is_none()
        {
            app.instance = instance.clone();
            app.registration = Some(instance);
        }
        Some(id)
    }

    /// Makes an app of a process tree, moving it into a new leaf.
    fn adopt_tree(&self, state: &mut State, pid: u32, class: &str, now: Instant) -> Option<u64> {
        if !state.proc.exists(pid) {
            return None;
        }
        // Bound to the process before anything acts on its number.
        let handle = ProcessHandle::open(pid)?;
        let app_id = if class.is_empty() {
            format!("pid-{pid}")
        } else {
            class.to_owned()
        };
        let leaf = Self::new_leaf(state, &app_id);
        if let Some(leaf) = &leaf {
            for p in state.proc.tree(pid) {
                if !state.protected_pids.contains(&p) {
                    let _ = leaf.move_process(p);
                }
            }
        }
        let mut app = App::new(app_id, leaf, now);
        app.set_main(pid, Some(handle));
        Some(Self::insert_app(state, app))
    }

    /// Feeds one of HyperWM's events (hyperde-session's event stream).
    pub fn handle_event(&self, event: &crate::hyperwm::Event) {
        use crate::hyperwm::Event;
        match event {
            Event::OpenWindow { address, class, .. } => self.window_opened(*address, class),
            Event::CloseWindow { address } => self.window_closed(*address),
            Event::BackgroundWindow {
                address,
                entered,
                pid,
                freezable,
                app_id,
            } => self.background_window(
                *address,
                *entered,
                u32::try_from(*pid).unwrap_or(0),
                *freezable,
                app_id,
            ),
            Event::BackgroundThaw { pid } => self.background_thaw(u32::try_from(*pid).unwrap_or(0)),
            Event::Other { name, data } if name == "activewindowv2" => {
                if let Some(address) = crate::hyperwm::parse_address(data.trim()) {
                    self.window_activated(address);
                }
            }
            Event::Other { .. } => {}
        }
    }

    /// `openwindow`: finds the window's process (`j/clients`) and attaches
    /// the window to its app. Xwayland windows do not map (section 4).
    pub fn window_opened(&self, address: u64, class: &str) {
        let clients = self.compositor().clients().unwrap_or_default();
        let Some(client) = clients.into_iter().find(|c| c.address == address) else {
            return;
        };
        if client.xwayland {
            return;
        }
        let class = if class.is_empty() {
            client.class.as_str()
        } else {
            class
        };
        let attached = {
            let mut state = self.lock();
            self.attach_window(&mut state, address, client.pid, class, Instant::now())
        };
        if attached.is_some() {
            self.bus().apps_changed();
        }
    }

    /// `closewindow`.
    pub fn window_closed(&self, address: u64) {
        let mut state = self.lock();
        let now = Instant::now();
        let Some(id) = state
            .apps
            .iter()
            .find(|(_, a)| a.windows.contains_key(&address))
            .map(|(id, _)| *id)
        else {
            return;
        };
        let was_background = state.apps[&id].background();
        if let Some(app) = state.apps.get_mut(&id) {
            app.windows.remove(&address);
        }
        let is_background = state.apps[&id].background();
        if was_background != is_background {
            self.background_changed(&mut state, id, is_background, now);
        }
        drop(state);
        self.bus().apps_changed();
    }

    /// `activewindowv2`: the app was used.
    pub fn window_activated(&self, address: u64) {
        let mut state = self.lock();
        let now = Instant::now();
        if let Some(app) = state
            .apps
            .values_mut()
            .find(|a| a.windows.contains_key(&address))
        {
            app.last_used = now;
        }
    }

    /// `backgroundwindow`: a window entered or left the background state.
    pub fn background_window(
        &self,
        address: u64,
        entered: bool,
        pid: u32,
        freezable: bool,
        app_id: &str,
    ) {
        // A window HyperDE has not attached is looked up as `openwindow`
        // looks it up: Xwayland windows do not map to apps
        // (docs/BACKGROUND.md section 4), and the event's process id of one
        // is an X client's, which must not be adopted.
        let known = self
            .lock()
            .apps
            .values()
            .any(|a| a.windows.contains_key(&address));
        if !known {
            let clients = self.compositor().clients().unwrap_or_default();
            match clients.iter().find(|c| c.address == address) {
                Some(client) if !client.xwayland => {}
                _ => return,
            }
        }
        let mut state = self.lock();
        let now = Instant::now();
        let Some(id) = self.attach_window(&mut state, address, pid, app_id, now) else {
            return;
        };
        let was = state.apps[&id].background();
        if let Some(app) = state.apps.get_mut(&id)
            && let Some(window) = app.windows.get_mut(&address)
        {
            window.background = entered;
            window.freezable = freezable;
            if !entered {
                app.last_used = now;
            }
        }
        let is = state.apps[&id].background();
        if was != is {
            self.background_changed(&mut state, id, is, now);
        }
        drop(state);
        self.bus().apps_changed();
    }

    /// An app entered or left the background.
    fn background_changed(&self, state: &mut State, id: u64, background: bool, now: Instant) {
        if background {
            let instance = {
                let Some(app) = state.apps.get_mut(&id) else {
                    return;
                };
                app.background_since = Some(now);
                app.freeze = Freeze::Running;
                app.refreeze_at = None;
                app.registration.clone()
            };
            // Section 3.7: the state is saved when the app leaves for the
            // background.
            if let Some(instance) = instance {
                self.bus().state_requested(&instance);
            }
            // The policy first: it knows whether the app is on the
            // never-stop list, whose score is not raised.
            self.apply_policy(state, id);
            self.raise_oom(state, id);
        } else {
            self.thaw_app(state, id, now);
            if let Some(app) = state.apps.get_mut(&id) {
                app.background_since = None;
                app.freeze = Freeze::Running;
                app.refreeze_at = None;
                Self::apply_nap(&state.config, app, false, false);
                if app.memory_high {
                    if let Some(c) = &app.cgroup {
                        let _ = c.set_memory_high(None);
                    }
                    app.memory_high = false;
                }
            }
            self.restore_oom(state, id);
        }
    }

    /// `backgroundthaw`: HyperWM needs a frozen client thawed (an
    /// activation, a start request, or its queue to drain); it freezes
    /// again after the delay.
    pub fn background_thaw(&self, pid: u32) {
        let mut state = self.lock();
        let now = Instant::now();
        if let Some(id) = Self::app_of_pid(&state, pid) {
            self.thaw_for_request(&mut state, id, now);
        }
    }

    /// Thaws an app for a request that must reach it, and schedules the
    /// freeze again.
    fn thaw_for_request(&self, state: &mut State, id: u64, now: Instant) {
        if state
            .apps
            .get(&id)
            .is_some_and(|a| a.freeze == Freeze::Frozen)
        {
            self.thaw_app(state, id, now);
            let delay = state.settings.freeze_delay;
            if let Some(app) = state.apps.get_mut(&id) {
                app.refreeze_at = Some(now + delay);
            }
        }
    }

    // ---- napping, memory and the OOM score ---------------------------------

    /// Writes an app's nap state when it changes: lower weights while
    /// napped, the processor cap while capped (section 3.5).
    fn apply_nap(config: &AppsConfig, app: &mut App, nap: bool, cap: bool) {
        let cap = nap && cap;
        let Some(cgroup) = &app.cgroup else {
            app.napped = nap;
            app.capped = cap;
            return;
        };
        if app.napped != nap {
            let (cpu, io) = if nap {
                (config.nap_cpu_weight, config.nap_io_weight)
            } else {
                (100, 100)
            };
            let _ = cgroup.set_cpu_weight(cpu);
            let _ = cgroup.set_io_weight(io);
            app.napped = nap;
        }
        if app.capped != cap {
            let _ = cgroup.set_cpu_max(cap.then_some(config.nap_cpu_max));
            app.capped = cap;
        }
    }

    fn raise_oom(&self, state: &mut State, id: u64) {
        let target = state.config.background_oom_score_adj;
        let Some(app) = state.apps.get(&id) else {
            return;
        };
        if app.never_stop {
            return;
        }
        let pids = Self::app_pids(state, app);
        let mut saved = Vec::new();
        for pid in pids {
            if state.apps[&id].oom_saved.contains_key(&pid) {
                continue;
            }
            if let Some(old) = state.proc.oom_score_adj(pid)
                && old < target
                && state.proc.set_oom_score_adj(pid, target).is_ok()
            {
                saved.push((pid, old));
            }
        }
        if let Some(app) = state.apps.get_mut(&id) {
            app.oom_saved.extend(saved);
        }
    }

    fn restore_oom(&self, state: &mut State, id: u64) {
        let Some(app) = state.apps.get(&id) else {
            return;
        };
        // Only processes that are still the app's get their score back: a
        // number that went to another process meanwhile keeps that
        // process's score.
        let current: HashSet<u32> = Self::app_pids(state, app).into_iter().collect();
        let saved: Vec<(u32, i32)> = match state.apps.get_mut(&id) {
            Some(app) => app.oom_saved.drain().collect(),
            None => return,
        };
        for (pid, old) in saved {
            if current.contains(&pid) {
                let _ = state.proc.set_oom_score_adj(pid, old);
            }
        }
    }

    /// Whether an app spawns processes that are not its own helpers (a
    /// terminal with a running build, a transfer or an ssh session).
    fn foreign_children(state: &State, app: &App, pids: &[u32]) -> bool {
        let Some(main) = app.main_pid else {
            return false;
        };
        let Some(main_exe) = state.proc.exe(main) else {
            return false;
        };
        pids.iter()
            .filter(|p| **p != main)
            .filter_map(|p| state.proc.exe(*p))
            .any(|exe| spare::is_foreign_child(&main_exe, &exe))
    }

    /// Recomputes whether an app is spared from the cap (section 3.5).
    fn compute_spared(state: &State, app: &App) -> bool {
        let pids = Self::app_pids(state, app);
        let spare = &state.spare;
        let by_pid = pids.iter().any(|p| {
            spare.playing_pids.contains(p)
                || spare.pipewire_pids.contains(p)
                || spare.inhibitor_pids.contains(p)
        });
        let work = app
            .registration
            .as_ref()
            .and_then(|r| state.registrations.get(r))
            .is_some_and(|r| !r.activities.is_empty());
        by_pid
            || work
            || spare.background_allowed.contains(&app.app_id)
            || Self::foreign_children(state, app, &pids)
    }

    /// Applies napping, the memory limit and protection to one app.
    fn apply_policy(&self, state: &mut State, id: u64) {
        let (background, spared, never_stop) = {
            let Some(app) = state.apps.get(&id) else {
                return;
            };
            let never_stop = state.settings.is_never_stop(&app.app_id)
                || app
                    .desktop_id
                    .as_deref()
                    .is_some_and(|d| state.settings.is_never_stop(d));
            (
                app.background(),
                Self::compute_spared(state, app),
                never_stop,
            )
        };
        let zram_free = state.zram.has_free_space(state.config.zram_free_divisor);
        let config = state.config.clone();
        let Some(app) = state.apps.get_mut(&id) else {
            return;
        };
        app.spared = spared;
        app.never_stop = never_stop;
        let nap = background && app.stop.is_none() && (!never_stop || config.nap_never_stop);
        Self::apply_nap(&config, app, nap, !spared);
        let Some(cgroup) = app.cgroup.clone() else {
            return;
        };
        // memory.high: background apps not spared, only while zram has free
        // space, never below the anonymous memory (section 3.6, layer 2).
        if background && !spared && zram_free {
            let high = cgroup
                .memory_anon()
                .saturating_add(config.memory_high_slack);
            let _ = cgroup.set_memory_high(Some(high));
            app.memory_high = true;
        } else if app.memory_high {
            let _ = cgroup.set_memory_high(None);
            app.memory_high = false;
        }
        // memory.low: apps in front are protected up to the cap.
        let low = if background || app.windows.is_empty() {
            0
        } else {
            cgroup.memory_current().min(config.memory_low_app_cap)
        };
        if low != app.memory_low {
            let _ = cgroup.set_memory_low(Some(low));
            app.memory_low = low;
        }
    }

    // ---- freezing ----------------------------------------------------------

    fn thaw_app(&self, state: &mut State, id: u64, now: Instant) {
        let Some(app) = state.apps.get_mut(&id) else {
            return;
        };
        match app.freeze {
            Freeze::Frozen => {}
            Freeze::Pending { .. } => {
                app.freeze = Freeze::Running;
                return;
            }
            _ => return,
        }
        if let Some(cgroup) = &app.cgroup {
            let _ = cgroup.set_frozen(false);
            let deadline = now + THAW_WAIT;
            while cgroup.frozen() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        app.freeze = Freeze::Running;
        let pids = app.window_pids();
        let instance = app.registration.clone();
        let compositor = self.compositor();
        for pid in pids {
            let _ = compositor.background_freeze(pid, false);
        }
        if let Some(instance) = instance {
            self.bus().thawed(&instance);
        }
        self.update_monitor(state);
    }

    fn update_monitor(&self, state: &State) {
        let names: Vec<(String, String)> = state
            .apps
            .values()
            .filter(|a| a.freeze == Freeze::Frozen)
            .filter_map(|a| {
                let instance = a.registration.as_ref()?;
                let bus_name = state.registrations.get(instance)?.bus_name.clone()?;
                Some((bus_name, instance.clone()))
            })
            .collect();
        self.bus().watch_frozen(names);
    }

    /// Whether an app may be frozen now (section 3.10).
    fn freeze_eligible(state: &State, app: &App, now: Instant) -> bool {
        let Some(instance) = &app.registration else {
            return false;
        };
        let Some(registration) = state.registrations.get(instance) else {
            return false;
        };
        state.settings.freeze
            && app.cgroup.is_some()
            && app.background()
            && app.freezable()
            && !app.spared
            && !app.never_stop
            && app.stop.is_none()
            && registration.activities.is_empty()
            && app.freeze == Freeze::Running
            && match app.refreeze_at {
                Some(at) => now >= at,
                None => app
                    .background_since
                    .is_some_and(|since| now >= since + state.settings.freeze_delay),
            }
    }

    // ---- the tick -----------------------------------------------------------

    /// Runs the policy at `now`: settings, spared apps, napping and memory,
    /// freezing and its timeouts, stops in progress, finished apps, and the
    /// PSI monitor with layers 1, 3 and 4. The worker calls it once a
    /// second; tests call it with their own clock.
    pub fn tick(&self, now: Instant) {
        let settings = self.shared.settings.settings();
        let mut changed = false;
        let mut state = self.lock();
        state.settings = settings;
        Self::reap_children(&mut state);

        let ids: Vec<u64> = state.apps.keys().copied().collect();
        for id in &ids {
            self.apply_policy(&mut state, *id);
            if state.apps.get(id).is_some_and(|a| a.background()) {
                // New processes of a background app get the raised score.
                self.raise_oom(&mut state, *id);
            }
        }

        // Freezing.
        for id in &ids {
            let Some(app) = state.apps.get(id) else {
                continue;
            };
            match app.freeze {
                Freeze::Pending { deadline, .. } if now >= deadline => {
                    if let Some(app) = state.apps.get_mut(id) {
                        app.freeze = Freeze::Declined;
                    }
                }
                Freeze::Running if Self::freeze_eligible(&state, app, now) => {
                    state.freeze_serial = state.freeze_serial.wrapping_add(1).max(1);
                    let serial = state.freeze_serial;
                    let timeout = state.config.freeze_ack_timeout;
                    let app = state.apps.get_mut(id).expect("present");
                    app.freeze = Freeze::Pending {
                        serial,
                        deadline: now + timeout,
                    };
                    app.refreeze_at = None;
                    let instance = app.registration.clone().unwrap_or_default();
                    self.bus().freezing(&instance, serial);
                }
                _ => {}
            }
        }

        // Stops in progress.
        for id in &ids {
            if self.advance_stop(&mut state, *id, now) {
                changed = true;
            }
        }

        // Finished apps.
        for id in &ids {
            let Some(app) = state.apps.get(id) else {
                continue;
            };
            let alive = match &app.cgroup {
                Some(c) => c.populated(),
                None => Self::main_alive(&state, app),
            };
            if !alive && (app.windows.is_empty() || app.stop.is_some()) {
                let app = state.apps.remove(id).expect("present");
                if let Some(c) = &app.cgroup {
                    let _ = c.remove();
                }
                changed = true;
            }
        }

        // Memory pressure.
        if let Some(pressure) = state.proc.memory_pressure() {
            let window = state.config.psi_window;
            if let Some(stall) = state.psi.sample(now, pressure, window) {
                state.stall = stall;
                state.level = kernel::pressure_level(
                    stall,
                    state.config.reclaim_some_stall,
                    state.config.stop_some_stall,
                    state.config.ask_full_stall,
                );
            }
        }
        if !state.ending {
            let level = state.level;
            if level >= PressureLevel::Reclaim {
                Self::reclaim(&mut state);
            }
            let mut stopped = false;
            if level >= PressureLevel::Stop
                && let Some(id) = Self::stop_candidate(&state)
            {
                self.stop_by_system(&mut state, id, now);
                stopped = true;
                changed = true;
            }
            if level >= PressureLevel::Ask && !stopped {
                self.maybe_open_dialog(&mut state, now);
            }
        }
        drop(state);
        if changed {
            self.bus().apps_changed();
        }
    }

    fn reap_children(state: &mut State) {
        state
            .children
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    }

    /// Layer 1: pages the least recently used background apps out.
    fn reclaim(state: &mut State) {
        let mut candidates: Vec<(Instant, Cgroup)> = state
            .apps
            .values()
            .filter(|a| a.background() && !a.spared && a.stop.is_none())
            .filter_map(|a| Some((a.last_used, a.cgroup.clone()?)))
            .collect();
        candidates.sort_by_key(|(used, _)| *used);
        for (_, cgroup) in candidates
            .into_iter()
            .take(state.config.reclaim_apps_per_tick)
        {
            let bytes = cgroup.memory_current() / state.config.reclaim_divisor.max(1);
            if bytes >= 1 << 20 {
                let _ = cgroup.reclaim(bytes);
            }
        }
    }

    /// Layer 3's choice: the least recently used HyperTK background app
    /// that section 3.4 does not keep out.
    fn stop_candidate(state: &State) -> Option<u64> {
        state
            .apps
            .iter()
            .filter(|(_, a)| {
                let Some(registration) = a
                    .registration
                    .as_ref()
                    .and_then(|r| state.registrations.get(r))
                else {
                    return false;
                };
                a.background()
                    && a.automatic_termination
                    && a.stop.is_none()
                    && !a.never_stop
                    && !a.spared
                    && registration.unsaved == 0
                    && registration.activities.is_empty()
            })
            .min_by_key(|(_, a)| a.last_used)
            .map(|(id, _)| *id)
    }

    /// Layer 3: kills a HyperTK app with `cgroup.kill`; its state is with
    /// HyperDE, so starting it again restores it.
    fn stop_by_system(&self, state: &mut State, id: u64, now: Instant) {
        let Some(app) = state.apps.get(&id) else {
            return;
        };
        let instance = app.instance.clone();
        let app_id = app.app_id.clone();
        let desktop_id = app.desktop_id.clone();
        self.kill_app(state, id);
        if let Some(app) = state.apps.get_mut(&id) {
            app.stop = Some(Stop {
                phase: StopPhase::Killed,
                deadline: now,
            });
        }
        state.stopped.insert(
            app_id,
            Stopped {
                instance,
                desktop_id,
            },
        );
    }

    fn kill_app(&self, state: &mut State, id: u64) {
        let Some(app) = state.apps.get(&id) else {
            return;
        };
        match &app.cgroup {
            Some(cgroup) => {
                let _ = cgroup.kill();
            }
            None => Self::signal_app(state, app, rustix::process::Signal::KILL),
        }
    }

    fn terminate_app(&self, state: &mut State, id: u64, now: Instant) {
        // A SIGTERM to a frozen process would stay pending (section 3.3).
        self.thaw_app(state, id, now);
        let Some(app) = state.apps.get(&id) else {
            return;
        };
        Self::signal_app(state, app, rustix::process::Signal::TERM);
    }

    fn close_windows(&self, state: &mut State, id: u64, now: Instant) {
        self.thaw_app(state, id, now);
        let Some(app) = state.apps.get(&id) else {
            return;
        };
        let compositor = self.compositor();
        for address in app.windows.keys() {
            let _ = compositor.close_window(*address);
        }
    }

    /// Moves a stop to its next phase at its deadline. Returns whether
    /// something changed.
    fn advance_stop(&self, state: &mut State, id: u64, now: Instant) -> bool {
        let Some(stop) = state.apps.get(&id).and_then(|a| a.stop) else {
            return false;
        };
        if now < stop.deadline {
            return false;
        }
        let grace = state.config.stop_grace;
        match stop.phase {
            StopPhase::Closing => {
                self.terminate_app(state, id, now);
                if let Some(app) = state.apps.get_mut(&id) {
                    app.stop = Some(Stop {
                        phase: StopPhase::Terminating,
                        deadline: now + grace,
                    });
                }
                true
            }
            StopPhase::Terminating => {
                self.kill_app(state, id);
                if let Some(app) = state.apps.get_mut(&id) {
                    app.stop = Some(Stop {
                        phase: StopPhase::Killed,
                        deadline: now,
                    });
                }
                true
            }
            StopPhase::Killed => false,
        }
    }

    /// Resolves an app id or instance token to apps (an instance token
    /// names one app; an app id every instance).
    fn resolve(state: &State, name: &str) -> Vec<u64> {
        let by_instance: Vec<u64> = state
            .apps
            .iter()
            .filter(|(_, a)| a.instance == name)
            .map(|(id, _)| *id)
            .collect();
        if !by_instance.is_empty() {
            return by_instance;
        }
        let stem = name.strip_suffix(".desktop").unwrap_or(name);
        state
            .apps
            .iter()
            .filter(|(_, a)| {
                a.app_id == stem
                    || a.desktop_id
                        .as_deref()
                        .is_some_and(|d| d.strip_suffix(".desktop") == Some(stem))
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// Force stop (docs/BACKGROUND.md section 3.3): thaws the app, SIGTERM
    /// to its processes, `cgroup.kill` after the grace period. An app the
    /// system stopped forgets its saved state.
    pub fn force_stop(&self, name: &str) -> fdo::Result<()> {
        let mut state = self.lock();
        let now = Instant::now();
        let ids = Self::resolve(&state, name);
        let stem = name.strip_suffix(".desktop").unwrap_or(name).to_owned();
        let forgotten = state.stopped.remove(&stem).or_else(|| {
            let key = state
                .stopped
                .iter()
                .find(|(_, s)| s.instance == name)
                .map(|(k, _)| k.clone())?;
            state.stopped.remove(&key)
        });
        if let Some(stopped) = &forgotten {
            state.store.remove(&stem, &stopped.instance);
        }
        if ids.is_empty() && forgotten.is_none() {
            return Err(not_found(name));
        }
        let grace = state.config.stop_grace;
        for id in ids {
            self.terminate_app(&mut state, id, now);
            if let Some(app) = state.apps.get_mut(&id) {
                app.stop = Some(Stop {
                    phase: StopPhase::Terminating,
                    deadline: now + grace,
                });
            }
        }
        drop(state);
        self.bus().apps_changed();
        Ok(())
    }

    // ---- the memory dialog ---------------------------------------------------

    /// The memory dialog's candidates (section 3.6, layer 4): the least
    /// recently used background app not on the never-stop list first, then
    /// the other background apps, then the apps in front by memory use.
    fn candidates(state: &State) -> Vec<u64> {
        let mut background: Vec<&u64> = Vec::new();
        let mut front: Vec<&u64> = Vec::new();
        for (id, app) in &state.apps {
            if app.stop.is_some() {
                continue;
            }
            if app.background() {
                background.push(id);
            } else {
                front.push(id);
            }
        }
        background.sort_by_key(|id| {
            let a = &state.apps[*id];
            (a.never_stop, a.last_used)
        });
        front.sort_by_key(|id| {
            let a = &state.apps[*id];
            let memory = a.cgroup.as_ref().map(|c| c.memory_current()).unwrap_or(0);
            (a.never_stop, std::cmp::Reverse(memory))
        });
        background.into_iter().chain(front).copied().collect()
    }

    fn maybe_open_dialog(&self, state: &mut State, now: Instant) {
        if state.dialog.is_some() {
            return;
        }
        if let Some((until, stall)) = state.dialog_cooldown {
            let rising =
                state.stall.full >= stall.full.saturating_mul(2) && !state.stall.full.is_zero();
            if now < until && !rising {
                return;
            }
        }
        let ids = Self::candidates(state);
        let Some(first) = ids.first() else { return };
        if state.apps[first].never_stop {
            // Every candidate is on the never-stop list: nothing to name.
            return;
        }
        let entries: Vec<AppEntry> = ids.iter().filter_map(|id| self.entry(state, *id)).collect();
        state.dialog_serial = state.dialog_serial.wrapping_add(1).max(1);
        let serial = state.dialog_serial;
        state.dialog = Some(Dialog {
            serial,
            answered: false,
        });
        state.dialog_cooldown = None;
        self.bus().open_memory_dialog(entries, serial);
    }

    /// The shell's answer `Chosen`: the user agreed to close the app. Its
    /// windows get the usual close requests, then SIGTERM, then
    /// `cgroup.kill` (section 3.6, layer 4).
    pub fn memory_dialog_chosen(&self, serial: u32, app_id: &str) {
        let mut state = self.lock();
        let now = Instant::now();
        match &mut state.dialog {
            Some(d) if d.serial == serial => d.answered = true,
            _ => return,
        }
        let grace = state.config.stop_grace;
        for id in Self::resolve(&state, app_id) {
            self.close_windows(&mut state, id, now);
            if let Some(app) = state.apps.get_mut(&id) {
                app.stop = Some(Stop {
                    phase: StopPhase::Closing,
                    deadline: now + grace,
                });
            }
        }
        drop(state);
        self.bus().apps_changed();
    }

    /// The shell's answer `NotNow`: nothing is closed and the dialog stays
    /// away for a while unless pressure keeps rising.
    pub fn memory_dialog_not_now(&self, serial: u32) {
        let mut state = self.lock();
        let now = Instant::now();
        let cooldown = state.config.dialog_cooldown;
        let stall = state.stall;
        match &mut state.dialog {
            Some(d) if d.serial == serial => d.answered = true,
            _ => return,
        }
        state.dialog_cooldown = Some((now + cooldown, stall));
    }

    /// The shell's `Closed`: the dialog went away (without an answer it
    /// counts as Not now).
    pub fn memory_dialog_closed(&self, serial: u32) {
        let mut state = self.lock();
        let now = Instant::now();
        let Some(dialog) = state.dialog else { return };
        if dialog.serial != serial {
            return;
        }
        if !dialog.answered {
            let stall = state.stall;
            state.dialog_cooldown = Some((now + state.config.dialog_cooldown, stall));
        }
        state.dialog = None;
    }

    /// `Open` failed (no shell on the bus): nothing is closed; the dialog
    /// is tried again later.
    pub fn memory_dialog_failed(&self, serial: u32) {
        let mut state = self.lock();
        if state.dialog.is_some_and(|d| d.serial == serial) {
            state.dialog = None;
            let now = Instant::now();
            let stall = state.stall;
            state.dialog_cooldown = Some((now + state.config.psi_window * 15, stall));
        }
    }

    // ---- D-Bus views -----------------------------------------------------------

    fn entry(&self, state: &State, id: u64) -> Option<AppEntry> {
        let app = state.apps.get(&id)?;
        let registration = app
            .registration
            .as_ref()
            .and_then(|r| state.registrations.get(r));
        let mut props: HashMap<String, OwnedValue> = HashMap::new();
        let mut put = |key: &str, value: OwnedValue| {
            props.insert(key.to_owned(), value);
        };
        put(
            "instance",
            OwnedValue::from(hyperde_dbus::zbus::zvariant::Str::from(
                app.instance.clone(),
            )),
        );
        let pids = Self::app_pids(state, app);
        put(
            "pids",
            OwnedValue::try_from(hyperde_dbus::zbus::zvariant::Value::from(pids)).ok()?,
        );
        put("background", OwnedValue::from(app.background()));
        put("napped", OwnedValue::from(app.napped));
        put("frozen", OwnedValue::from(app.freeze == Freeze::Frozen));
        put("hypertk", OwnedValue::from(registration.is_some()));
        put("never_stop", OwnedValue::from(app.never_stop));
        put(
            "memory",
            OwnedValue::from(app.cgroup.as_ref().map(|c| c.memory_current()).unwrap_or(0)),
        );
        put(
            "unsaved_changes",
            OwnedValue::from(registration.is_some_and(|r| r.unsaved > 0)),
        );
        put(
            "work_in_progress",
            OwnedValue::from(registration.is_some_and(|r| !r.activities.is_empty())),
        );
        put(
            "last_used",
            OwnedValue::from(Self::monotonic_of(state, app.last_used)),
        );
        put("spared", OwnedValue::from(app.spared));
        put("stopped_by_system", OwnedValue::from(false));
        Some((app.app_id.clone(), props))
    }

    fn stopped_entry(app_id: &str, stopped: &Stopped, never_stop: bool) -> AppEntry {
        let mut props: HashMap<String, OwnedValue> = HashMap::new();
        props.insert(
            "instance".into(),
            OwnedValue::from(hyperde_dbus::zbus::zvariant::Str::from(
                stopped.instance.clone(),
            )),
        );
        if let Ok(pids) =
            OwnedValue::try_from(hyperde_dbus::zbus::zvariant::Value::from(Vec::<u32>::new()))
        {
            props.insert("pids".into(), pids);
        }
        for (key, value) in [
            ("background", true),
            ("napped", false),
            ("frozen", false),
            ("hypertk", true),
            ("never_stop", never_stop),
            ("unsaved_changes", false),
            ("work_in_progress", false),
            ("spared", false),
            ("stopped_by_system", true),
        ] {
            props.insert(key.into(), OwnedValue::from(value));
        }
        props.insert("memory".into(), OwnedValue::from(0u64));
        props.insert("last_used".into(), OwnedValue::from(0u64));
        (app_id.to_owned(), props)
    }

    /// The running apps (`GetRunningApps`), and the apps the system stopped
    /// whose state it keeps.
    pub fn running_apps(&self) -> Vec<AppEntry> {
        let state = self.lock();
        let mut entries: Vec<AppEntry> = state
            .apps
            .keys()
            .filter_map(|id| self.entry(&state, *id))
            .collect();
        entries.extend(
            state
                .stopped
                .iter()
                .map(|(id, s)| Self::stopped_entry(id, s, state.settings.is_never_stop(id))),
        );
        entries
    }

    /// The memory dialog's candidates (`GetMemoryCandidates`).
    pub fn memory_candidates(&self) -> Vec<AppEntry> {
        let state = self.lock();
        Self::candidates(&state)
            .into_iter()
            .filter_map(|id| self.entry(&state, id))
            .collect()
    }

    // ---- org.hyperde.AppState ---------------------------------------------------

    fn check_caller<'a>(
        state: &'a mut State,
        caller: &Option<String>,
        instance: &str,
    ) -> fdo::Result<&'a mut Registration> {
        let registration = state
            .registrations
            .get_mut(instance)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("unknown instance {instance}")))?;
        if registration.bus_name.is_some() && registration.bus_name != *caller {
            return Err(fdo::Error::AccessDenied(
                "the instance belongs to another connection".into(),
            ));
        }
        Ok(registration)
    }

    /// `Register`.
    pub fn register(
        &self,
        caller: Option<String>,
        app_id: &str,
        instance: &str,
    ) -> fdo::Result<String> {
        if !store::valid_component(app_id) {
            return Err(fdo::Error::InvalidArgs(format!(
                "invalid app id {app_id:?}"
            )));
        }
        let instance = if instance.is_empty() {
            store::new_token()
        } else if store::valid_component(instance) {
            instance.to_owned()
        } else {
            return Err(fdo::Error::InvalidArgs(format!(
                "invalid instance token {instance:?}"
            )));
        };
        {
            let mut state = self.lock();
            if let Some(existing) = state.registrations.get(&instance)
                && existing.bus_name.is_some()
                && existing.bus_name != caller
            {
                return Err(fdo::Error::AccessDenied(
                    "the instance is registered by another connection".into(),
                ));
            }
            state.registrations.insert(
                instance.clone(),
                Registration {
                    app_id: app_id.to_owned(),
                    bus_name: caller.clone(),
                    next_activity: 1,
                    ..Registration::default()
                },
            );
        }
        if let Some(caller) = &caller {
            self.bus().resolve_caller(&instance, caller);
        }
        Ok(instance)
    }

    /// The D-Bus side found a registration's process: the registration
    /// links to the app holding it (now, or when its first window maps).
    pub fn registration_pid(&self, instance: &str, pid: u32) {
        let changed = {
            let mut state = self.lock();
            let Some(registration) = state.registrations.get_mut(instance) else {
                return;
            };
            registration.pid = Some(pid);
            let app_id = registration.app_id.clone();
            match Self::app_of_registrant(&state, pid) {
                Some(id) => {
                    for (other, app) in state.apps.iter_mut() {
                        if *other != id && app.registration.as_deref() == Some(instance) {
                            app.registration = None;
                        }
                    }
                    let app = state.apps.get_mut(&id).expect("present");
                    app.registration = Some(instance.to_owned());
                    app.instance = instance.to_owned();
                    if app.provisional_id {
                        app.app_id = app_id;
                        app.provisional_id = false;
                    }
                    true
                }
                None => false,
            }
        };
        if changed {
            self.bus().apps_changed();
        }
    }

    /// A bus name left the bus: its registrations end.
    pub fn bus_name_lost(&self, name: &str) {
        let mut state = self.lock();
        let gone: Vec<String> = state
            .registrations
            .iter()
            .filter(|(_, r)| r.bus_name.as_deref() == Some(name))
            .map(|(i, _)| i.clone())
            .collect();
        for instance in &gone {
            state.registrations.remove(instance);
            for app in state.apps.values_mut() {
                if app.registration.as_deref() == Some(instance.as_str()) {
                    app.registration = None;
                }
            }
        }
    }

    /// `PushState`.
    pub fn push_state(
        &self,
        caller: Option<String>,
        instance: &str,
        data: &[u8],
        persist: bool,
    ) -> fdo::Result<()> {
        let mut state = self.lock();
        let app_id = Self::check_caller(&mut state, &caller, instance)?
            .app_id
            .clone();
        state
            .store
            .put(&app_id, instance, data, persist)
            .map_err(|e| fdo::Error::Failed(format!("cannot store the state: {e}")))
    }

    /// `Restore`.
    pub fn restore(&self, caller: Option<String>, instance: &str) -> fdo::Result<Vec<u8>> {
        let mut state = self.lock();
        let app_id = Self::check_caller(&mut state, &caller, instance)?
            .app_id
            .clone();
        Ok(state.store.get(&app_id, instance).unwrap_or_default())
    }

    /// `DisableSuddenTermination` (`delta` +1) and
    /// `EnableSuddenTermination` (-1).
    pub fn change_unsaved(
        &self,
        caller: Option<String>,
        instance: &str,
        more: bool,
    ) -> fdo::Result<()> {
        {
            let mut state = self.lock();
            let registration = Self::check_caller(&mut state, &caller, instance)?;
            if more {
                registration.unsaved = registration.unsaved.saturating_add(1);
            } else if registration.unsaved == 0 {
                return Err(fdo::Error::InvalidArgs("no unsaved changes to end".into()));
            } else {
                registration.unsaved -= 1;
            }
        }
        self.bus().apps_changed();
        Ok(())
    }

    /// `BeginActivity`.
    pub fn begin_activity(
        &self,
        caller: Option<String>,
        instance: &str,
        reason: &str,
    ) -> fdo::Result<u32> {
        let id = {
            let mut state = self.lock();
            let registration = Self::check_caller(&mut state, &caller, instance)?;
            let id = registration.next_activity.max(1);
            registration.next_activity = id.wrapping_add(1).max(1);
            registration.activities.insert(id, reason.to_owned());
            // Work in progress ends a pending freeze and spares the app.
            let ids: Vec<u64> = state
                .apps
                .iter()
                .filter(|(_, a)| a.registration.as_deref() == Some(instance))
                .map(|(id, _)| *id)
                .collect();
            let now = Instant::now();
            for app in ids {
                self.thaw_app(&mut state, app, now);
                self.apply_policy(&mut state, app);
            }
            id
        };
        self.bus().apps_changed();
        Ok(id)
    }

    /// `EndActivity`.
    pub fn end_activity(
        &self,
        caller: Option<String>,
        instance: &str,
        activity: u32,
    ) -> fdo::Result<()> {
        {
            let mut state = self.lock();
            let registration = Self::check_caller(&mut state, &caller, instance)?;
            if registration.activities.remove(&activity).is_none() {
                return Err(fdo::Error::InvalidArgs(format!(
                    "unknown activity {activity}"
                )));
            }
        }
        self.bus().apps_changed();
        Ok(())
    }

    /// `AcknowledgeFreezing`: the app handed over its state and stopped its
    /// timers; HyperDE freezes it and tells HyperWM.
    pub fn acknowledge_freezing(
        &self,
        caller: Option<String>,
        instance: &str,
        serial: u32,
    ) -> fdo::Result<()> {
        let mut state = self.lock();
        Self::check_caller(&mut state, &caller, instance)?;
        let now = Instant::now();
        let Some(id) = state
            .apps
            .iter()
            .find(|(_, a)| a.registration.as_deref() == Some(instance))
            .map(|(id, _)| *id)
        else {
            return Err(not_found(instance));
        };
        let app = state.apps.get_mut(&id).expect("present");
        match app.freeze {
            Freeze::Pending {
                serial: s,
                deadline,
            } if s == serial && now <= deadline + Duration::from_millis(1) => {}
            Freeze::Pending { serial: s, .. } if s == serial => {
                app.freeze = Freeze::Declined;
                return Err(fdo::Error::Failed("acknowledged too late".into()));
            }
            _ => {
                return Err(fdo::Error::InvalidArgs(format!(
                    "no freeze with serial {serial}"
                )));
            }
        }
        let Some(cgroup) = app.cgroup.clone() else {
            app.freeze = Freeze::Running;
            return Ok(());
        };
        if !app.background() {
            app.freeze = Freeze::Running;
            return Ok(());
        }
        cgroup
            .set_frozen(true)
            .map_err(|e| fdo::Error::Failed(format!("cannot freeze: {e}")))?;
        app.freeze = Freeze::Frozen;
        let pids = app.window_pids();
        let compositor = self.compositor();
        for pid in pids {
            let _ = compositor.background_freeze(pid, true);
        }
        self.update_monitor(&state);
        drop(state);
        self.bus().apps_changed();
        Ok(())
    }

    /// `Thaw` (the shell, before a frozen app's tray menu or notification
    /// action): by app id, or by process when the id is empty. The app
    /// freezes again after the delay.
    pub fn thaw(&self, app_id: &str, pid: u32) -> fdo::Result<()> {
        let mut state = self.lock();
        let now = Instant::now();
        let ids = if app_id.is_empty() {
            Self::app_of_pid(&state, pid).into_iter().collect()
        } else {
            Self::resolve(&state, app_id)
        };
        for id in ids {
            self.thaw_for_request(&mut state, id, now);
        }
        Ok(())
    }

    /// The bus monitor saw a method call for a frozen app (by instance):
    /// it thaws at once and freezes again after the delay.
    pub fn thaw_for_bus_call(&self, instance: &str) {
        let mut state = self.lock();
        let now = Instant::now();
        let ids: Vec<u64> = state
            .apps
            .iter()
            .filter(|(_, a)| a.registration.as_deref() == Some(instance))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.thaw_for_request(&mut state, id, now);
        }
    }

    // ---- ending the session ----------------------------------------------------

    fn remaining(state: &State) -> usize {
        state
            .apps
            .values()
            .filter(|a| match &a.cgroup {
                Some(c) => c.populated(),
                None => Self::main_alive(state, a),
            })
            .count()
    }

    /// Step 1 of the power-off sequence (docs/BACKGROUND.md section 3.3):
    /// thaws frozen apps, kills at once the HyperTK apps that report no
    /// unsaved changes, and sends every other app its windows' close
    /// requests. `grace` is how long the session waits before
    /// [`Apps::terminate_remaining`].
    pub fn begin_session_end(&self, grace: Duration) -> EndProgress {
        let _ = grace;
        let mut state = self.lock();
        state.ending = true;
        let now = Instant::now();
        if let Some(dialog) = state.dialog.take() {
            let _ = dialog;
            self.bus().close_memory_dialog();
        }
        let ids: Vec<u64> = state.apps.keys().copied().collect();
        for id in ids {
            self.thaw_app(&mut state, id, now);
            let app = &state.apps[&id];
            // Killed at once: a HyperTK app without unsaved changes, unless it
            // runs programs that are not its own helpers (a HyperTK terminal
            // with an editor or a build in it): those are not built with
            // HyperTK and get the usual close requests with their app
            // (docs/BACKGROUND.md sections 1 and 3.3).
            let sudden = app
                .registration
                .as_ref()
                .and_then(|r| state.registrations.get(r))
                .is_some_and(|r| r.unsaved == 0)
                && !Self::foreign_children(&state, app, &Self::app_pids(&state, app));
            if sudden {
                self.kill_app(&mut state, id);
                if let Some(app) = state.apps.get_mut(&id) {
                    app.stop = Some(Stop {
                        phase: StopPhase::Killed,
                        deadline: now,
                    });
                }
            } else {
                self.close_windows(&mut state, id, now);
            }
        }
        let remaining = state.apps.values().filter(|a| a.stop.is_none()).count();
        EndProgress { remaining }
    }

    /// How many apps still run (the session waits while it falls).
    pub fn end_progress(&self) -> EndProgress {
        let mut state = self.lock();
        Self::reap_children(&mut state);
        EndProgress {
            remaining: Self::remaining(&state),
        }
    }

    /// Step 2: SIGTERM to the apps still running, then SIGKILL
    /// (`cgroup.kill`) after `grace`. Blocks until the apps are gone or the
    /// grace period and a last second after the kill have passed, then
    /// clears the session's saved states.
    pub fn terminate_remaining(&self, grace: Duration) -> EndProgress {
        let start = Instant::now();
        {
            let mut state = self.lock();
            state.ending = true;
            let ids: Vec<u64> = state.apps.keys().copied().collect();
            for id in ids {
                self.terminate_app(&mut state, id, start);
            }
        }
        let wait = |until: Instant| loop {
            let left = self.end_progress().remaining;
            if left == 0 || Instant::now() >= until {
                return left;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut left = wait(start + grace);
        if left > 0 {
            {
                let mut state = self.lock();
                let ids: Vec<u64> = state.apps.keys().copied().collect();
                for id in ids {
                    self.kill_app(&mut state, id);
                }
            }
            left = wait(Instant::now() + Duration::from_secs(1));
        }
        let state = self.lock();
        state.store.clear_session();
        EndProgress { remaining: left }
    }

    // ---- the worker -------------------------------------------------------------

    /// Starts the worker thread that calls [`Apps::tick`] every
    /// `config.tick` (and at once after [`Apps::wake`]). It ends with
    /// [`Apps::stop_worker`].
    pub fn start_worker(&self) -> io::Result<std::thread::JoinHandle<()>> {
        let apps = self.clone();
        std::thread::Builder::new()
            .name("hyperde-apps".into())
            .spawn(move || {
                let interval = apps.lock().config.tick;
                loop {
                    {
                        let stop = apps
                            .shared
                            .stop_worker
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if *stop {
                            return;
                        }
                        let (stop, _) = apps
                            .shared
                            .wake
                            .wait_timeout(stop, interval)
                            .unwrap_or_else(|e| e.into_inner());
                        if *stop {
                            return;
                        }
                    }
                    apps.tick(Instant::now());
                }
            })
    }

    /// Starts a thread that waits on a PSI trigger on the system's memory
    /// pressure ("some" stall of layer 3's threshold per PSI window; no
    /// capability needed for a 2 s window) and wakes the worker when it
    /// fires, so that the policy runs at once instead of at its next tick.
    /// It ends with [`Apps::stop_worker`].
    pub fn start_psi_trigger(&self) -> io::Result<std::thread::JoinHandle<()>> {
        let (path, stall, window) = {
            let state = self.lock();
            (
                state.proc.memory_pressure_path(),
                state.config.reclaim_some_stall,
                state.config.psi_window,
            )
        };
        let trigger = kernel::psi_trigger(&path, false, stall, window)?;
        let apps = self.clone();
        std::thread::Builder::new()
            .name("hyperde-psi".into())
            .spawn(move || {
                use rustix::event::{PollFd, PollFlags, Timespec};
                let timeout = Timespec {
                    tv_sec: 1,
                    tv_nsec: 0,
                };
                loop {
                    if *apps
                        .shared
                        .stop_worker
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                    {
                        return;
                    }
                    let mut fds = [PollFd::new(&trigger, PollFlags::PRI)];
                    match rustix::event::poll(&mut fds, Some(&timeout)) {
                        Ok(_) => {
                            let events = fds[0].revents();
                            if events.contains(PollFlags::ERR) {
                                return;
                            }
                            if events.contains(PollFlags::PRI) {
                                apps.wake();
                            }
                        }
                        Err(rustix::io::Errno::INTR) => {}
                        Err(_) => return,
                    }
                }
            })
    }

    /// Runs the policy soon.
    pub fn wake(&self) {
        self.shared.wake.notify_all();
    }

    /// Ends the worker.
    pub fn stop_worker(&self) {
        *self
            .shared
            .stop_worker
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = true;
        self.shared.wake.notify_all();
    }

    /// The saved-state store (for the session's cleanup and tests).
    pub fn state_store(&self) -> store::StateStore {
        self.lock().store.clone()
    }

    /// The leaf cgroup of the app holding a process (tests and the
    /// settings' diagnostics).
    pub fn cgroup_of(&self, pid: u32) -> Option<PathBuf> {
        let state = self.lock();
        let id = Self::app_of_pid(&state, pid)?;
        state.apps[&id].cgroup.as_ref().map(|c| c.path().to_owned())
    }

    /// The memory pressure level of the last sample.
    pub fn pressure_level(&self) -> PressureLevel {
        self.lock().level
    }

    /// The configuration.
    pub fn config(&self) -> AppsConfig {
        self.lock().config.clone()
    }

    /// Takes the tunables of `config` (a reload of the settings): the
    /// grace periods, nap limits, OOM score, stall thresholds, memory limits,
    /// the terminal and the tick apply from the next evaluation. The kernel
    /// roots, the cgroup root and the session's directories stay as the
    /// session set them up, and the memory pressure trigger and the leaves'
    /// `memory.low` keep the values of the setup (they apply at the next
    /// login).
    pub fn retune(&self, config: &AppsConfig) {
        let mut state = self.lock();
        let kept = state.config.clone();
        state.config = AppsConfig {
            roots: kept.roots,
            cgroup_root: kept.cgroup_root,
            runtime_dir: kept.runtime_dir,
            state_home: kept.state_home,
            data_dirs: kept.data_dirs,
            ..config.clone()
        };
        drop(state);
        self.wake();
    }
}
