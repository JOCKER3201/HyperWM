// The session's loop. Translated from
// HyperDE's session script (class `Session`: `run`, `start_compositor`,
// `track_instance`, `request_environment`, `environment_ready`,
// `start_due_services`, `stop_everything`, `control`, `accept_environment`,
// `current_dev`, `phone_output`; `run_session`; this project's code): the
// compositor is started behind HyperWM's crash watchdog, its instance is
// found by its lock file and its request socket, HyperWM is asked to report
// the environment it gives its children (`hyperde report-env` through
// `dispatch exec`), and the services start in order once it did or the wait
// ran out; a crashing service comes back, a request never ends the session,
// SIGTERM, SIGINT and SIGHUP end it. Designed anew (docs/ARCHITECTURE.md
// section 5, docs/BACKGROUND.md section 3.3, docs/PICTURE.md section 4.17):
// the two modes, the session bus when the login session has none, the
// activation environment, the portals and the accessibility bus, XDG
// autostart, the end of the session through the shell's dialog and logind,
// the power-off sequence with the background apps, the background apps'
// worker with its memory pressure trigger and PipeWire watcher, and the
// session's processes protected against the OOM killer (section 3.6).
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.
//
// A new compositor instance (HyperWM's watchdog started it again after
// a crash) no longer restarts the running services (docs/PICTURE.md section
// 4.17: "a compositor crash restarts the session's compositor, the services
// keep running"): a service that lost its Wayland connection ends and comes
// back by its restart policy with the new instance's environment.
//
// The session ends its services in reverse order (docs/PICTURE.md
// section 4.17), where the script went in configuration order.

//! The session's loop.

use std::collections::{HashMap, VecDeque};
use std::io::BufRead;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyperde_dbus::end_session_dialog::DialogSignal;
use hyperde_dbus::zbus::zvariant::{OwnedValue, Value};
use hyperde_dbus::{EndSessionAction, InhibitFlags};

use hypertk_luaconf::catalogue::Apply;
use hypertk_luaconf::data::Snapshot;
use hypertk_luaconf::watch::{Debounce, Watcher};

use crate::apps::Apps;
use crate::config::{Config, ConfigError, DevConfig, Mode, ServiceSpec, SharedSnapshot, Source};
use crate::hyperwm::{EventStream, HyperWm, Instance, find_instance, process_alive};
use crate::session::autostart;
use crate::session::control;
use crate::session::dbus::{self, Bus, Command};
use crate::session::env::{self, Env, SessionVariables};
use crate::session::service::{self, Service, State};
use crate::session::wake::{self, WakePipe};
use crate::zram::session::{BackgroundSwitch, ZramSession};
use crate::{session_debug, session_error, session_info, session_warn};

/// How often the loop looks after the services when nothing happens.
pub const TICK: Duration = Duration::from_millis(250);

/// How long the compositor gets after SIGTERM at the end of the session.
pub const COMPOSITOR_STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// How often HyperDE looks for the compositor's instance.
pub const DISCOVERY_INTERVAL: f64 = 0.5;

/// How often HyperDE tries to connect to the instance's event socket.
pub const EVENTS_RETRY: f64 = 2.0;

/// HyperWM's reported environments kept (the newest).
pub const REPORTS_KEPT: usize = 4;

/// The compositor's log in the state directory.
pub const COMPOSITOR_LOG: &str = "hyperwm.log";

/// The portal service HyperDE starts once the activation environment is set.
pub const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";

/// How long the service manager's environment command may take.
const SERVICE_MANAGER_TIMEOUT: Duration = Duration::from_secs(3);

/// The accessibility bus.
pub const ACCESSIBILITY_SERVICE: &str = "org.a11y.Bus";

/// How long the session start waits for the privileged helper's cgroup
/// delegation before it starts the compositor anyway (docs/BACKGROUND.md
/// section 7). A helper that runs answers within milliseconds; one that is
/// being started, or does not answer, no longer holds up the login: its
/// answer is applied when it arrives.
pub const DELEGATION_WAIT: Duration = Duration::from_millis(500);

/// Why the session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    /// The compositor exited by itself.
    CompositorExited,
    /// SIGTERM, SIGINT or SIGHUP.
    Signal(i32),
    /// Log out, power off or reboot, asked for over D-Bus (and confirmed).
    Action(EndSessionAction),
}

/// HyperWM's background switch as the zram side of the session drives it:
/// the current instance's `background on|off`, and the apps' model.
struct SessionSwitch {
    instance: Mutex<Option<HyperWm>>,
    apps: Option<Apps>,
}

impl BackgroundSwitch for SessionSwitch {
    fn set_background(&self, on: bool) -> std::io::Result<()> {
        let instance = self
            .instance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotConnected))?;
        instance.set_background(on)?;
        if let Some(apps) = &self.apps {
            apps.set_background_enabled(on);
        }
        Ok(())
    }
}

/// The monotonic clock in seconds since the session started.
struct Clock(Instant);

impl Clock {
    fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
}

/// The session.
pub struct Session {
    /// The settings as the session started (the keys read once at the start
    /// keep these values until the next login).
    config: Config,
    /// Where the settings come from.
    source: Source,
    /// The newest snapshot of hyperde.lua, shared with the background apps.
    snapshot: SharedSnapshot,
    /// Follows hyperde.lua's files; `None` when it cannot (no live reload).
    watcher: Option<Watcher>,
    mode: Mode,
    login: Env,
    runtime_dir: PathBuf,
    state_dir: PathBuf,
    services: Vec<Service>,
    socket_path: PathBuf,
    clock: Clock,
    compositor: Option<Child>,
    compositor_status: Option<i32>,
    instance: Option<Instance>,
    instance_seen: f64,
    last_signature: Option<String>,
    next_discovery: f64,
    events: Option<EventStream>,
    next_events_connect: f64,
    reported_env: VecDeque<(String, Env)>,
    fallback_signature: Option<String>,
    session_bus: Option<(Child, String)>,
    bus: Option<Bus>,
    commands: Option<mpsc::Receiver<Command>>,
    apps: Option<Apps>,
    switch: Option<Arc<SessionSwitch>>,
    /// The privileged helper's answer to the cgroup delegation, while it has
    /// not arrived (`None` in the channel: no delegated cgroup).
    delegation: Option<mpsc::Receiver<Option<PathBuf>>>,
    zram: Option<Arc<ZramSession>>,
    zram_watcher: Option<crate::zram::session::ZramWatcher>,
    apps_bus: Option<crate::apps::dbus::DbusSide>,
    /// The background apps' worker and memory pressure threads, joined at
    /// the end of the session after [`Apps::stop_worker`].
    apps_threads: Vec<std::thread::JoinHandle<()>>,
    /// The PipeWire watcher; dropped at the end of the session.
    pipewire: Option<crate::apps::pipewire::PipewireWatch>,
    /// Whether the session finished starting once (autostart, portals).
    started: bool,
    /// The signature the activation environment was last set for.
    activation_signature: Option<String>,
    autostart: Vec<(f64, autostart::Launch)>,
    autostarted: Vec<Child>,
    dialog: Option<(EndSessionAction, Instant)>,
    end: Option<EndReason>,
}

/// `shlex.quote`: a word the shell reads back as it is.
pub fn shell_quote(word: &str) -> String {
    let safe = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(&b));
    if safe {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}

/// Asks the root helper for a delegated cgroup subtree over the system
/// connection of `shared` (see [`Session::request_delegation`]); logs what it
/// answered.
fn delegate_cgroup(shared: &dbus::Shared) -> Option<PathBuf> {
    let result = shared
        .system()
        .map_err(|e| e.to_string())
        .and_then(|system| {
            hyperde_dbus::memory::MemoryProxyBlocking::new(&system)
                .and_then(|proxy| proxy.delegate_cgroup())
                .map_err(|e| e.to_string())
        });
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => {
            session_warn!("the privileged helper delegated no cgroup subtree: {error}");
            return None;
        }
    };
    let path = reply
        .get("path")
        .and_then(|v| <&str>::try_from(v).ok())
        .filter(|p| p.starts_with('/'));
    let Some(path) = path else {
        session_warn!("the privileged helper's answer names no delegated cgroup");
        return None;
    };
    let warnings: Vec<String> = reply
        .get("warnings")
        .and_then(|v| <Vec<String>>::try_from(v.try_clone().ok()?).ok())
        .unwrap_or_default();
    for warning in &warnings {
        session_warn!("cgroup delegation: {warning}");
    }
    session_info!("cgroup {path} is delegated to the session");
    Some(PathBuf::from(path))
}

/// A status as the session exits with it: Python's returncode, with a
/// signal's `-s` turned into `128 + s`.
pub fn exit_status(status: Option<i32>) -> i32 {
    match status {
        Some(s) if s < 0 => 128 - s,
        Some(s) => s,
        None => 1,
    }
}

impl Session {
    /// A session with its settings (where they come from and their first
    /// snapshot), mode and login environment.
    pub fn new(
        source: Source,
        snapshot: Snapshot,
        mode: Mode,
        login: Env,
        runtime_dir: PathBuf,
        state_dir: PathBuf,
    ) -> Session {
        let config = Config::from_snapshot(&snapshot);
        let services = config
            .services
            .iter()
            .map(|spec| Service::new(spec.clone(), &state_dir))
            .collect();
        let socket_path = control::socket_path(&runtime_dir, std::process::id());
        Session {
            config,
            source,
            snapshot: SharedSnapshot::new(snapshot),
            watcher: None,
            mode,
            login,
            runtime_dir,
            state_dir,
            services,
            socket_path,
            clock: Clock(Instant::now()),
            compositor: None,
            compositor_status: None,
            instance: None,
            instance_seen: 0.0,
            last_signature: None,
            next_discovery: 0.0,
            events: None,
            next_events_connect: 0.0,
            reported_env: VecDeque::new(),
            fallback_signature: None,
            session_bus: None,
            bus: None,
            commands: None,
            apps: None,
            switch: None,
            delegation: None,
            zram: None,
            zram_watcher: None,
            apps_bus: None,
            apps_threads: Vec::new(),
            pipewire: None,
            started: false,
            activation_signature: None,
            autostart: Vec::new(),
            autostarted: Vec::new(),
            dialog: None,
            end: None,
        }
    }

    /// The session's own variables.
    fn variables(&self, dev: Vec<(String, String)>) -> SessionVariables {
        SessionVariables {
            mode: self.mode,
            socket: self.socket_path.clone(),
            session_bus: self.session_bus.as_ref().map(|(_, a)| a.clone()),
            accessibility: self.config.accessibility_in(self.mode),
            dev,
        }
    }

    /// The environment the compositor starts with.
    fn base_env(&self) -> Env {
        // The shell runs in the compositor's process: dev goes to it (the
        // output to play a phone on must be named; the compositor does not
        // run yet to name its built-in panel).
        let dev = match self.mode {
            Mode::HyperDe => {
                crate::config::dev_variables(&self.config.dev, &self.config.dev.phone_output)
            }
            Mode::Standalone => Vec::new(),
        };
        env::base_env(&self.login, &self.variables(dev))
    }

    /// `dev` as the newest snapshot has it (the shell's options apply when
    /// it starts again; a file that fails on a reload keeps its last good
    /// values).
    fn current_dev(&self) -> DevConfig {
        Config::from_snapshot(&self.snapshot.get()).dev
    }

    /// Follows hyperde.lua's files (spec 3.5); without a watcher the
    /// settings apply at the next login only.
    fn start_watcher(&mut self) {
        let set = self
            .source
            .plan()
            .watch_set(&self.snapshot.get().generation().required_paths());
        match Watcher::new(&set, Debounce::default()) {
            Ok(watcher) => self.watcher = Some(watcher),
            Err(error) => session_warn!(
                "cannot follow the settings files: {error}; changes apply at the next login"
            ),
        }
    }

    /// Drains the watcher and evaluates the settings again once its burst
    /// of changes is over.
    fn poll_watcher(&mut self) {
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };
        let now = Instant::now();
        if let Err(error) = watcher.on_readable(now) {
            session_warn!("following the settings files: {error}");
        }
        if let Some(trigger) = watcher.poll(now) {
            let names: Vec<String> = trigger
                .changed
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            session_info!("settings files changed: {}", names.join(", "));
            self.reload_settings();
        }
    }

    /// One new generation of hyperde.lua (spec 3.7): the live keys apply now
    /// (dev when a service starts again, apps, background through the shared
    /// snapshot, the restart policy of the services), the keys read at the
    /// start are logged as applying at the next login.
    pub fn reload_settings(&mut self) {
        let previous = self.snapshot.get();
        let next = Arc::new(self.source.evaluate(Some(&previous)));
        for line in crate::config::failed_files(&next) {
            session_warn!("{line}");
        }
        for line in crate::config::problems(&next) {
            session_warn!("{line}");
        }
        let catalogue = hyperde_config::catalogue();
        let changed = next.changed(&previous);
        let mut apps_changed = false;
        let mut dev_changed = false;
        for key in &changed {
            let apply = catalogue.get(key).map_or(Apply::Live, |desc| desc.apply);
            match (apply, key.0.first().map(String::as_str)) {
                (Apply::NextLogin, _) => {
                    session_info!("{key} changed: it applies at the next login");
                }
                (Apply::Live, Some("apps")) => apps_changed = true,
                (Apply::Live, Some("dev")) => dev_changed = true,
                (Apply::Live, Some("background")) => {
                    session_info!("{key} changed: the background apps follow it now");
                }
                (Apply::Live, Some("portal")) => {
                    session_debug!("{key} changed: the portal reads it itself");
                }
                (Apply::Live, _) => {
                    session_info!("{key} changed: it has no effect (moved setting)");
                }
            }
        }
        let config = Config::from_snapshot(&next);
        self.snapshot.set(next.clone());
        if dev_changed {
            session_info!(
                "developer options read anew: {}; the shell's apply when it starts again",
                config.dev.to_json()
            );
        }
        if apps_changed {
            self.retune_apps(&config);
        }
        self.update_services(&config.services);
        if let Some(watcher) = self.watcher.as_mut() {
            let set = self
                .source
                .plan()
                .watch_set(&next.generation().required_paths());
            if let Err(error) = watcher.update(&set) {
                session_warn!("following the settings files: {error}");
            }
        }
        session_info!("settings reloaded ({} keys changed)", changed.len());
    }

    /// The services of a new generation: the restart policy of a running
    /// service applies now; added, removed and otherwise changed services
    /// apply at the next login.
    fn update_services(&mut self, specs: &[ServiceSpec]) {
        for service in &mut self.services {
            match specs.iter().find(|s| s.name == service.spec.name) {
                Some(spec) => {
                    let policy = (spec.restart_delay, spec.max_restarts, spec.restart_window);
                    let current = (
                        service.spec.restart_delay,
                        service.spec.max_restarts,
                        service.spec.restart_window,
                    );
                    if policy != current {
                        service.spec.restart_delay = spec.restart_delay;
                        service.spec.max_restarts = spec.max_restarts;
                        service.spec.restart_window = spec.restart_window;
                        session_info!("{}: the restart policy changed", spec.name);
                    }
                    if spec.command != service.spec.command
                        || spec.optional != service.spec.optional
                    {
                        session_info!(
                            "{}: the changed command applies at the next login",
                            spec.name
                        );
                    }
                }
                None => session_info!(
                    "{}: removed from the settings; it stops at the next login",
                    service.spec.name
                ),
            }
        }
        for spec in specs {
            if !self.services.iter().any(|s| s.spec.name == spec.name) {
                session_info!("{}: a new service; it starts at the next login", spec.name);
            }
        }
    }

    /// The background apps' configuration from `config.apps` over the
    /// defaults of the login session.
    fn apps_config(&self, config: &Config) -> crate::apps::AppsConfig {
        let login = self.login.clone();
        let mut apps = crate::apps::AppsConfig::from_lookup(|name| login.get(name).cloned());
        for (key, value) in &config.apps {
            let applied = match key.as_str() {
                "cgroup-mount" => {
                    apps.roots.cgroup_mount = PathBuf::from(value);
                    Ok(())
                }
                "proc-root" => {
                    apps.roots.proc_root = PathBuf::from(value);
                    Ok(())
                }
                "sys-root" => {
                    apps.roots.sys_root = PathBuf::from(value);
                    Ok(())
                }
                _ => apps.set(key, value),
            };
            if let Err(error) = applied {
                session_warn!("{error}");
            }
        }
        apps
    }

    /// The background apps' tunables of a new generation (the kernel roots
    /// and the cgroup layout stay as the session set them up).
    fn retune_apps(&self, config: &Config) {
        let Some(apps) = &self.apps else {
            return;
        };
        apps.retune(&self.apps_config(config));
        session_info!("the background apps' settings changed and apply now");
    }

    /// The output `dev` plays a phone on: the one it names, else the first
    /// built-in panel HyperWM has; empty for none.
    fn phone_output(&self, dev: &DevConfig) -> String {
        if !(dev.enabled && dev.phone) {
            return String::new();
        }
        if !dev.phone_output.is_empty() {
            return dev.phone_output.clone();
        }
        let Some(instance) = &self.instance else {
            return String::new();
        };
        match HyperWm::new(&self.runtime_dir, &instance.signature).request("j/monitors") {
            Ok(json) => {
                let panel = env::built_in_panel(&json);
                if panel.is_empty() {
                    session_warn!(
                        "dev.phone: no built-in panel to play a phone on; dev.phone_output names another output"
                    );
                }
                panel
            }
            Err(error) => {
                session_warn!("dev.phone: cannot list the outputs: {error}");
                String::new()
            }
        }
    }

    /// The environment of the services and autostart entries.
    fn service_env(&self) -> Env {
        let Some(instance) = &self.instance else {
            return self.base_env();
        };
        let reported = self
            .reported_env
            .iter()
            .find(|(sig, _)| *sig == instance.signature)
            .map(|(_, e)| e);
        let dev = self.current_dev();
        let dev_vars = crate::config::dev_variables(&dev, &self.phone_output(&dev));
        env::service_env(
            reported,
            &self.base_env(),
            &self.variables(Vec::new()),
            &instance.signature,
            &instance.wayland_socket,
            &dev_vars,
        )
    }

    /// Runs the session; returns its exit status.
    pub fn run(mut self) -> i32 {
        let wake = match WakePipe::new() {
            Ok(w) => w,
            Err(error) => {
                session_error!("cannot make the session's wake-up pipe: {error}");
                return 1;
            }
        };
        if let Err(error) = wake::install_signal_handlers(&wake) {
            session_error!("cannot handle signals: {error}");
        }
        let listener = match control::open(&self.socket_path) {
            Ok(l) => l,
            Err(error) => {
                session_error!(
                    "cannot open the control socket {}: {error}",
                    self.socket_path.display()
                );
                return 1;
            }
        };
        self.start_watcher();
        self.start_bus(&wake);
        self.start_apps();
        if let Some(bus) = &self.bus {
            bus.request_names();
        }
        self.start_compositor();
        let mut next_error_log = 0.0;
        if self.compositor.is_some() {
            self.run_loop(&wake, &listener, &mut next_error_log);
        }
        let reason = self.end.unwrap_or(EndReason::CompositorExited);
        if let EndReason::Signal(signal) = reason {
            session_info!("received signal {signal}, ending the session");
        }
        self.end_everything(reason);
        drop(listener);
        let _ = std::fs::remove_file(&self.socket_path);
        wake::restore_signal_handlers();
        match reason {
            EndReason::Action(_) => 0,
            _ => exit_status(self.compositor_status),
        }
    }

    fn run_loop(&mut self, wake: &WakePipe, listener: &UnixListener, next_error_log: &mut f64) {
        while self.end.is_none() {
            let (control_ready, wake_ready, events_ready) = {
                let wake_fd = wake.fd();
                let mut fds = vec![
                    rustix::event::PollFd::new(listener, rustix::event::PollFlags::IN),
                    rustix::event::PollFd::new(&wake_fd, rustix::event::PollFlags::IN),
                ];
                let events_fd = self.events.as_ref().map(|e| e.fd());
                if let Some(fd) = &events_fd {
                    fds.push(rustix::event::PollFd::new(fd, rustix::event::PollFlags::IN));
                }
                // The settings watcher wakes the loop; its debounce is
                // checked at every tick (TICK is above its quiet time).
                let watcher_fd = self.watcher.as_ref().map(Watcher::fd);
                if let Some(fd) = &watcher_fd {
                    fds.push(rustix::event::PollFd::new(fd, rustix::event::PollFlags::IN));
                }
                let timeout = rustix::event::Timespec {
                    tv_sec: 0,
                    tv_nsec: TICK.as_nanos() as i64,
                };
                let _ = rustix::event::poll(&mut fds, Some(&timeout));
                let ready = |i: usize| fds.get(i).is_some_and(|f| !f.revents().is_empty());
                (ready(0), ready(1), ready(2))
            };
            if control_ready {
                self.handle_client(listener);
            }
            if wake_ready {
                if let Some(&signal) = wake.drain().last() {
                    self.end = Some(EndReason::Signal(signal));
                    break;
                }
                self.handle_commands();
            }
            if events_ready && let Some(events) = self.events.as_mut() {
                let lines = events.read_events();
                let closed = events.is_closed();
                if let Some(apps) = &self.apps {
                    for event in &lines {
                        apps.handle_event(event);
                    }
                }
                if closed {
                    self.events = None;
                    self.next_events_connect = self.clock.now() + EVENTS_RETRY;
                }
            }
            if self.end.is_some() {
                break;
            }
            if let Some(child) = self.compositor.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                let status = service::status_code(status);
                session_info!("compositor exited with status {status}");
                self.compositor_status = Some(status);
                self.compositor = None;
                self.end = Some(EndReason::CompositorExited);
                break;
            }
            let now = self.clock.now();
            // A bug in looking after the session must not end it; it is
            // logged (at most every 10 s).
            let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.tick(now)));
            if tick.is_err() && now >= *next_error_log {
                session_error!("unexpected error; the session goes on");
                *next_error_log = now + 10.0;
            }
        }
    }

    fn tick(&mut self, now: f64) {
        self.poll_watcher();
        self.apply_late_delegation();
        for service in &mut self.services {
            service.reap(now);
        }
        self.track_instance(now);
        self.start_due_services(now);
        self.connect_events(now);
        self.run_autostart(now);
        self.autostarted
            .retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
        if let Some((action, deadline)) = self.dialog
            && Instant::now() >= deadline
        {
            session_warn!(
                "the shell did not answer the end-session dialog; {} does not happen",
                dbus::action_noun(action)
            );
            self.dialog = None;
        }
        if let (Some(apps), Some(bus)) = (&self.apps, &self.bus) {
            let list = bus
                .shared
                .inhibitors
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let pids: Vec<u32> = list
                .holding(InhibitFlags::IDLE.union(InhibitFlags::SUSPEND))
                .into_iter()
                .map(|i| i.object.pid)
                .filter(|&p| p != 0)
                .collect();
            drop(list);
            apps.set_inhibitor_pids(pids);
        }
    }

    /// The session bus: the login session's, or one HyperDE starts; then
    /// HyperDE's objects and names on it.
    fn start_bus(&mut self, wake: &WakePipe) {
        let mut address = self
            .login
            .get("DBUS_SESSION_BUS_ADDRESS")
            .filter(|a| !a.is_empty())
            .cloned();
        if address.is_none() {
            match self.start_session_bus() {
                Ok((child, started)) => {
                    session_info!("started the session bus (pid {}) at {started}", child.id());
                    address = Some(started.clone());
                    self.session_bus = Some((child, started));
                }
                Err(error) => session_error!(
                    "the login session has no session bus and none could start: {error}"
                ),
            }
        }
        let Some(address) = address else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        match Bus::start(&address, self.mode, tx, wake.waker()) {
            Ok(bus) => {
                self.bus = Some(bus);
                self.commands = Some(rx);
            }
            Err(error) => session_error!("cannot serve HyperDE on the session bus: {error}"),
        }
    }

    /// Starts a message bus (`session_bus` with `--nofork
    /// --print-address=1`) and reads its address.
    fn start_session_bus(&self) -> std::io::Result<(Child, String)> {
        let mut argv = self.config.session_bus.clone();
        argv.push("--nofork".into());
        argv.push("--print-address=1".into());
        let env = env::base_env(&self.login, &self.variables(Vec::new()));
        let program =
            service::which(&argv[0], env.get("PATH").map(String::as_str)).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("{} is not installed", argv[0]),
                )
            })?;
        let mut command = std::process::Command::new(program);
        command
            .args(&argv[1..])
            .env_clear()
            .envs(&env)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and runs in the child.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()
                    .map(|_| ())
                    .map_err(std::io::Error::from)
            });
        }
        let mut child = command.spawn()?;
        let mut line = String::new();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no output"))?;
        std::io::BufReader::new(stdout).read_line(&mut line)?;
        let address = line.trim().to_owned();
        if address.is_empty() {
            let _ = service::stop_group(&mut child, Duration::from_secs(1));
            return Err(std::io::Error::other("the bus printed no address"));
        }
        Ok((child, address))
    }

    /// The background apps (HyperDE mode): the model, its cgroups, its
    /// objects on the bus, its worker; and zram's side.
    fn start_apps(&mut self) {
        if self.mode != Mode::HyperDe {
            return;
        }
        let mut config = self.apps_config(&self.config);
        // docs/BACKGROUND.md section 7: without a systemd user manager no
        // cgroup subtree is delegated to the session, so the root helper
        // makes one. A configured `cgroup-root` is the owner's own
        // delegation and is left alone. The session waits for the helper's
        // answer only briefly (children stay in the cgroup they start in, so
        // an answer before the compositor starts places it at once); a later
        // answer is applied when it arrives (`apply_late_delegation`).
        let mut pending = None;
        if config.cgroup_root.is_none()
            && let Some(answer) = self.request_delegation()
        {
            match answer.recv_timeout(DELEGATION_WAIT) {
                Ok(Some(path)) => config.cgroup_root = Some(path),
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    session_info!(
                        "the privileged helper has not answered within {} ms; the session starts and sets the background apps' cgroups up once it does",
                        DELEGATION_WAIT.as_millis()
                    );
                    pending = Some(answer);
                }
            }
        }
        // The background section of hyperde.lua, as the newest snapshot has
        // it at every tick of the worker.
        let apps = Apps::new(config, self.snapshot.clone());
        if pending.is_none()
            && let Err(error) = apps.setup()
        {
            session_warn!("background apps run without cgroups: {error}");
        }
        self.delegation = pending;
        if let Some(bus) = &self.bus {
            self.apps_bus = serve_apps(&apps, bus);
        }
        match apps.start_worker() {
            Ok(worker) => self.apps_threads.push(worker),
            Err(error) => session_warn!("cannot start the background apps' worker: {error}"),
        }
        // docs/BACKGROUND.md section 3.6: memory pressure wakes the worker at
        // once instead of at its next tick.
        match apps.start_psi_trigger() {
            Ok(trigger) => self.apps_threads.push(trigger),
            Err(error) => session_warn!(
                "no memory pressure trigger ({error}); the background apps' policy runs at its ticks only"
            ),
        }
        // docs/BACKGROUND.md section 3.5: apps with a PipeWire node of their
        // own are spared. The watcher connects as the login session's
        // clients do and retries while PipeWire is not up.
        let options = hypertk_pipewire::ConnectOptions::from_lookup(|name| {
            self.login.get(name).map(std::ffi::OsString::from)
        });
        let candidates = hypertk_pipewire::socket_candidates(&options);
        let missing = candidates.iter().all(
            |c| matches!(c, hypertk_pipewire::connection::SocketAddress::Path(p) if !p.exists()),
        );
        if missing {
            session_warn!("PipeWire is not up yet; HyperDE follows its streams once it is");
        }
        match crate::apps::pipewire::watch(apps.clone(), options) {
            Ok(watch) => self.pipewire = Some(watch),
            Err(error) => session_warn!(
                "cannot follow PipeWire's streams: {error}; apps with one are not spared"
            ),
        }
        let switch = Arc::new(SessionSwitch {
            instance: Mutex::new(None),
            apps: Some(apps.clone()),
        });
        if let Some(bus) = &self.bus {
            let notifier = Arc::new(crate::zram::session::DbusNotifier::new(
                bus.shared.client().clone(),
            ));
            let zram = Arc::new(ZramSession::new(switch.clone(), notifier));
            match bus.shared.system() {
                Ok(system) => match crate::zram::session::watch(system, zram.clone()) {
                    Ok(watcher) => self.zram_watcher = Some(watcher),
                    Err(error) => session_warn!("cannot follow zram: {error}"),
                },
                Err(error) => {
                    session_warn!("{error}; zram counts as missing");
                    zram.update(false);
                }
            }
            self.zram = Some(zram);
        }
        self.switch = Some(switch);
        self.apps = Some(apps);
    }

    fn start_compositor(&mut self) {
        let env = self.base_env();
        let argv = self.config.compositor_for(self.mode).to_vec();
        let program = service::which(&argv[0], env.get("PATH").map(String::as_str))
            .map_or_else(|| argv[0].clone(), |p| p.to_string_lossy().into_owned());
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.state_dir.join(COMPOSITOR_LOG));
        let started = log.and_then(|log| service::spawn_in_own_session(&argv, &env, Some(log)));
        match started {
            Ok(child) => {
                session_info!(
                    "compositor started (pid {}): {}, from {program}",
                    child.id(),
                    argv.join(" ")
                );
                if let Some(apps) = &self.apps
                    && let Err(error) =
                        apps.place_session_process(child.id(), crate::apps::SessionRole::Compositor)
                {
                    session_debug!("the compositor stays in HyperDE's cgroup: {error}");
                }
                self.protect_processes(vec![std::process::id(), child.id()]);
                self.compositor = Some(child);
            }
            Err(error) => {
                session_error!("cannot start the compositor {}: {error}", argv.join(" "));
                self.compositor_status = Some(1);
            }
        }
    }

    fn track_instance(&mut self, now: f64) {
        if let Some(instance) = &self.instance
            && !process_alive(instance.pid)
        {
            session_warn!("HyperWM instance {} is gone", instance.signature);
            self.instance = None;
            self.events = None;
            if let Some(switch) = &self.switch {
                *switch.instance.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        if self.instance.is_some() || now < self.next_discovery {
            return;
        }
        self.next_discovery = now + DISCOVERY_INTERVAL;
        let Some(compositor) = self.compositor.as_ref() else {
            return;
        };
        let Some(found) = find_instance(&self.runtime_dir, compositor.id() as i32) else {
            return;
        };
        session_info!(
            "HyperWM instance {} is up on {}",
            found.signature,
            found.wayland_socket
        );
        if self
            .last_signature
            .as_ref()
            .is_some_and(|last| *last != found.signature)
        {
            session_info!("the compositor started again; the services keep running");
        }
        // The compositor (and the shell in its process) runs below HyperWM's
        // crash watchdog; a new instance after a crash is protected again.
        if let Ok(pid) = u32::try_from(found.pid)
            && pid != compositor.id()
        {
            self.protect_processes(vec![pid]);
        }
        let hyperwm = HyperWm::new(&self.runtime_dir, &found.signature);
        self.last_signature = Some(found.signature.clone());
        self.instance = Some(found.clone());
        self.instance_seen = now;
        self.events = None;
        self.next_events_connect = 0.0;
        if let Some(switch) = &self.switch {
            *switch.instance.lock().unwrap_or_else(|e| e.into_inner()) = Some(hyperwm.clone());
        }
        if let Some(apps) = &self.apps {
            apps.set_compositor(Arc::new(hyperwm.clone()));
        }
        if let Some(zram) = &self.zram {
            // HyperWM starts with the background state off.
            zram.resync();
        }
        self.request_environment(&hyperwm);
    }

    /// Has HyperWM run `hyperde report-env`, so that the report holds the
    /// environment HyperWM gives its children.
    fn request_environment(&self, hyperwm: &HyperWm) {
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "hyperde".into());
        let command = format!("{} report-env", shell_quote(&exe));
        match hyperwm.dispatch_exec(&command) {
            Ok(()) => session_info!(
                "asked HyperWM instance {} to report its environment",
                hyperwm.signature()
            ),
            Err(error) => {
                let text = error.to_string();
                let lines: Vec<&str> = text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect();
                session_warn!(
                    "HyperWM did not take the request to report its environment: {}",
                    lines.join(" | ")
                );
            }
        }
    }

    /// Asks the root helper (`org.hyperde.Memory1` on the system bus) to
    /// delegate a cgroup subtree to this session and to move HyperDE into it
    /// (docs/BACKGROUND.md section 7, "Expected constraints"), on a thread of
    /// its own: the receiver gets the delegated cgroup below the cgroup
    /// mount, or `None`. The call is answered within the system connection's
    /// method timeout; a missing helper is a warning, and the apps' setup
    /// then uses the session's own cgroup if that is delegated to the user
    /// already. `None` without a session bus (no system connection either).
    fn request_delegation(&self) -> Option<mpsc::Receiver<Option<PathBuf>>> {
        let shared = self.bus.as_ref()?.shared.clone();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("hyperde-delegate".into())
            .spawn(move || {
                let _ = tx.send(delegate_cgroup(&shared));
            });
        match spawned {
            Ok(_) => Some(rx),
            Err(error) => {
                session_warn!("cannot ask the privileged helper for a cgroup subtree: {error}");
                None
            }
        }
    }

    /// The helper's answer, when it arrives after the session started: the
    /// apps' layout is made in the delegated cgroup (or, without one, in the
    /// session's own when that is delegated already), and the compositor and
    /// the services that started before it go to their leaves.
    fn apply_late_delegation(&mut self) {
        let Some(answer) = &self.delegation else {
            return;
        };
        let path = match answer.try_recv() {
            Ok(path) => path,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        self.delegation = None;
        let Some(apps) = &self.apps else {
            return;
        };
        if let Some(path) = path {
            apps.set_cgroup_root(path);
        }
        if let Err(error) = apps.setup() {
            session_warn!("background apps run without cgroups: {error}");
            return;
        }
        let compositor = self.compositor.as_ref().map(Child::id);
        let instance = self
            .instance
            .as_ref()
            .and_then(|i| u32::try_from(i.pid).ok());
        for pid in compositor.into_iter().chain(instance) {
            if let Err(error) =
                apps.place_session_process(pid, crate::apps::SessionRole::Compositor)
            {
                session_debug!("process {pid} of the compositor stays where it started: {error}");
            }
        }
        for pid in self.services.iter().filter_map(Service::pid) {
            let _ = apps.place_session_process(pid, crate::apps::SessionRole::Session);
        }
        session_info!("the background apps' cgroups are set up");
    }

    /// Asks the root helper (`org.hyperde.Memory1` on the system bus) to give
    /// the session's own processes a moderately negative `oom_score_adj`
    /// (docs/BACKGROUND.md section 3.6, layer 5: the compositor, the shell in
    /// its process, and HyperDE). The call runs on a thread of its own, so
    /// that a helper being activated does not hold up the session; a missing
    /// helper is a warning.
    fn protect_processes(&self, pids: Vec<u32>) {
        let Some(bus) = &self.bus else {
            session_debug!(
                "no session bus; processes {pids:?} are not protected against the OOM killer"
            );
            return;
        };
        let shared = bus.shared.clone();
        let spawned = std::thread::Builder::new()
            .name("hyperde-protect".into())
            .spawn(move || {
                let result = shared
                    .system()
                    .map_err(|e| e.to_string())
                    .and_then(|system| {
                        hyperde_dbus::memory::MemoryProxyBlocking::new(&system)
                            .and_then(|proxy| proxy.protect_processes(&pids))
                            .map_err(|e| e.to_string())
                    });
                match result {
                    Ok(()) => {
                        session_info!("processes {pids:?} are protected against the OOM killer")
                    }
                    Err(error) => session_warn!(
                        "cannot protect processes {pids:?} against the OOM killer: {error}"
                    ),
                }
            });
        if let Err(error) = spawned {
            session_warn!("cannot protect the session's processes against the OOM killer: {error}");
        }
    }

    fn connect_events(&mut self, now: f64) {
        if self.events.is_some() || now < self.next_events_connect {
            return;
        }
        let Some(instance) = &self.instance else {
            return;
        };
        match HyperWm::new(&self.runtime_dir, &instance.signature).events() {
            Ok(stream) => self.events = Some(stream),
            Err(_) => self.next_events_connect = now + EVENTS_RETRY,
        }
    }

    /// True once HyperWM reported its environment, or the wait for it ran
    /// out.
    fn environment_ready(&mut self, now: f64) -> bool {
        let Some(instance) = &self.instance else {
            return false;
        };
        let signature = instance.signature.clone();
        if self.reported_env.iter().any(|(s, _)| *s == signature) {
            return true;
        }
        if now - self.instance_seen < self.config.env_timeout {
            return false;
        }
        if self.fallback_signature.as_deref() != Some(signature.as_str()) {
            self.fallback_signature = Some(signature);
            session_warn!(
                "HyperWM did not report its environment within {:.0} s, so the services start without DISPLAY and the configuration's env values",
                self.config.env_timeout
            );
        }
        true
    }

    fn start_due_services(&mut self, now: f64) {
        if self.instance.is_none() || !self.environment_ready(now) {
            return;
        }
        let signature = self.instance.as_ref().map(|i| i.signature.clone());
        let mut env: Option<Env> = None;
        if self.activation_signature != signature {
            let e = self.service_env();
            self.update_activation_environment(&e);
            self.activation_signature = signature;
            env = Some(e);
        }
        for index in 0..self.services.len() {
            let due = {
                let s = &self.services[index];
                s.wanted && !s.running() && s.state == State::Waiting && now >= s.next_start
            };
            if !due {
                continue;
            }
            if env.is_none() {
                env = Some(self.service_env());
            }
            let e = env.as_ref().expect("built above");
            if self.services[index].start(e)
                && let (Some(apps), Some(pid)) = (&self.apps, self.services[index].pid())
            {
                let _ = apps.place_session_process(pid, crate::apps::SessionRole::Session);
            }
        }
        if !self.started {
            self.started = true;
            let e = env.unwrap_or_else(|| self.service_env());
            self.session_started(&e, now);
        }
    }

    /// The first time the environment is ready: the portals, the
    /// accessibility bus and autostart; then the session runs.
    fn session_started(&mut self, env: &Env, now: f64) {
        if let Some(bus) = &self.bus {
            if self.config.portals_in(self.mode) {
                // A portal left running from an earlier session of the same
                // service manager has that session's desktop: it restarts with
                // this one's (the portal configuration follows the desktop).
                let desktop = env.get("XDG_CURRENT_DESKTOP").cloned().unwrap_or_default();
                bus.start_service_for_desktop(PORTAL_SERVICE, desktop);
            }
            if self.config.accessibility_in(self.mode) {
                bus.start_service(ACCESSIBILITY_SERVICE, Some(dbus::enable_accessibility));
            }
        }
        if self.config.autostart_in(self.mode) {
            let login = self.login.clone();
            let lookup = move |name: &str| login.get(name).cloned();
            let dirs = autostart::autostart_dirs(&lookup);
            let desktops_value = env.get("XDG_CURRENT_DESKTOP").cloned().unwrap_or_default();
            let desktops = autostart::current_desktops(&desktops_value);
            let path = env.get("PATH").map(String::as_str);
            for entry in autostart::collect_entries(&dirs) {
                match autostart::decide(&entry, &desktops, path) {
                    Ok(launch) => self.autostart.push((now + launch.delay, launch)),
                    Err(why) => {
                        session_debug!("autostart: {} is left out: {why}", entry.path.display())
                    }
                }
            }
        }
        if let Some(bus) = &self.bus {
            bus.shared.set_running(true);
        }
        session_info!("the session runs");
    }

    fn run_autostart(&mut self, now: f64) {
        if self.autostart.iter().all(|(due, _)| *due > now) {
            return;
        }
        let env = self.service_env();
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.autostart)
            .into_iter()
            .partition(|(due, _)| *due <= now);
        self.autostart = later;
        for (_, launch) in due {
            self.launch_autostart(&launch, &env);
        }
    }

    fn launch_autostart(&mut self, launch: &autostart::Launch, env: &Env) {
        if let Some(apps) = &self.apps {
            let command: Vec<String> = launch.argv.iter().map(|a| shell_quote(a)).collect();
            let mut options: HashMap<String, OwnedValue> = HashMap::new();
            if let Ok(v) = OwnedValue::try_from(Value::from(launch.id.as_str())) {
                options.insert("app_id".into(), v);
            }
            if let Some(dir) = &launch.working_directory
                && let Ok(v) = OwnedValue::try_from(Value::from(dir.as_str()))
            {
                options.insert("working_directory".into(), v);
            }
            let environment: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
            if let Ok(v) = OwnedValue::try_from(Value::from(environment)) {
                options.insert("environment".into(), v);
            }
            match apps.launch_command(&command.join(" "), "", &options) {
                Ok(pid) => session_info!("autostart: started {} (pid {pid})", launch.id),
                Err(error) => session_warn!("autostart: cannot start {}: {error}", launch.id),
            }
            return;
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.state_dir.join("autostart.log"))
            .ok();
        let mut env = env.clone();
        if let Some(dir) = &launch.working_directory {
            env.insert("PWD".into(), dir.clone());
        }
        match service::spawn_in_own_session_in(
            &launch.argv,
            &env,
            log,
            launch.working_directory.as_deref().map(Path::new),
        ) {
            Ok(child) => {
                session_info!("autostart: started {} (pid {})", launch.id, child.id());
                self.autostarted.push(child);
            }
            Err(error) => session_warn!("autostart: cannot start {}: {error}", launch.id),
        }
    }

    /// Sets the bus's activation environment (services it starts get the
    /// session's variables, as `dbus-update-activation-environment --all`
    /// does under systemd).
    fn update_activation_environment(&self, env: &Env) {
        let Some(bus) = &self.bus else {
            return;
        };
        let variables = env::activation_environment(env);
        match bus.update_activation_environment(&variables) {
            Ok(()) => session_info!(
                "the bus's activation environment has the session's {} variables",
                variables.len()
            ),
            Err(error) => session_warn!("cannot set the bus's activation environment: {error}"),
        }
        self.update_service_manager_environment(env, &variables);
    }

    /// Hands the session's variables to the service manager that starts the
    /// bus's activated services (`activation_env_command`, `dinitctl setenv`
    /// by default). Under turnstile the session bus activates services through
    /// the user's dinit, which starts them with its own environment: without
    /// this the portals ran without XDG_CURRENT_DESKTOP and WAYLAND_DISPLAY, so
    /// the desktop portal did not read HyperDE's portal configuration and
    /// offered no settings (the window button layout, the color scheme).
    fn update_service_manager_environment(&self, env: &Env, variables: &HashMap<String, String>) {
        let argv = &self.config.activation_env_command;
        if argv.is_empty() {
            return;
        }
        let Some(program) = service::which(&argv[0], env.get("PATH").map(String::as_str)) else {
            session_info!(
                "{} is not installed: the service manager keeps its own environment",
                argv[0]
            );
            return;
        };
        let pairs = env::assignments(variables);
        let spawned = std::process::Command::new(&program)
            .args(&argv[1..])
            .args(&pairs)
            .env_clear()
            .envs(env)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                session_warn!("cannot run {}: {error}", program.display());
                return;
            }
        };
        let deadline = Instant::now() + SERVICE_MANAGER_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        match status {
            Some(status) if status.success() => session_info!(
                "the service manager's activation environment has the session's {} variables",
                pairs.len()
            ),
            Some(status) => {
                let mut text = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut stderr, &mut text);
                }
                session_warn!("{} failed ({status}): {}", program.display(), text.trim());
            }
            None => session_warn!(
                "{} did not end within {} s",
                program.display(),
                SERVICE_MANAGER_TIMEOUT.as_secs()
            ),
        }
    }

    fn handle_commands(&mut self) {
        let commands: Vec<Command> = match &self.commands {
            Some(rx) => rx.try_iter().collect(),
            None => Vec::new(),
        };
        for command in commands {
            match command {
                Command::Act(action) => self.act(action),
                Command::Dialog(action) => self.open_dialog(action),
                Command::DialogAnswer(signal) => self.dialog_answered(signal),
            }
        }
    }

    fn open_dialog(&mut self, action: EndSessionAction) {
        let Some(bus) = &self.bus else {
            return;
        };
        match bus.shared.open_dialog(action, self.config.dialog_timeout) {
            Ok(()) => {
                session_info!("asked the shell to confirm {}", dbus::action_noun(action));
                let wait = Duration::from_secs(u64::from(self.config.dialog_timeout) + 30);
                self.dialog = Some((action, Instant::now() + wait));
            }
            Err(error) => session_warn!(
                "the shell's end-session dialog cannot open: {error}; {} does not happen",
                dbus::action_noun(action)
            ),
        }
    }

    fn dialog_answered(&mut self, signal: DialogSignal) {
        let Some((action, _)) = self.dialog else {
            session_debug!("the shell sent {} with no dialog open", signal.member());
            return;
        };
        match signal {
            DialogSignal::Canceled | DialogSignal::Closed => {
                session_info!(
                    "the shell's dialog was {}",
                    if signal == DialogSignal::Canceled {
                        "canceled"
                    } else {
                        "closed"
                    }
                );
                self.dialog = None;
            }
            confirmed if confirmed == DialogSignal::confirmed(action) => {
                self.dialog = None;
                self.act(action);
            }
            other => session_warn!(
                "the shell confirmed {} for a dialog about {}; ignored",
                other.member(),
                dbus::action_noun(action)
            ),
        }
    }

    fn act(&mut self, action: EndSessionAction) {
        match action {
            EndSessionAction::Suspend => {
                let Some(bus) = &self.bus else {
                    return;
                };
                let shared = bus.shared.clone();
                let _ = std::thread::Builder::new()
                    .name("hyperde-suspend".into())
                    .spawn(move || match shared.logind_act(EndSessionAction::Suspend) {
                        Ok(()) => session_info!("suspending"),
                        Err(error) => session_warn!("cannot suspend: {error}"),
                    });
            }
            other => {
                session_info!(
                    "{} was asked for; ending the session",
                    dbus::action_noun(other)
                );
                self.end = Some(EndReason::Action(other));
            }
        }
    }

    /// The end of the session (docs/BACKGROUND.md section 3.3): the apps
    /// get their close requests and a grace period (when the end was asked
    /// for), then SIGTERM and SIGKILL; then the services in reverse order;
    /// the compositor last; then logind powers off or reboots.
    fn end_everything(&mut self, reason: EndReason) {
        if let Some(bus) = &self.bus {
            bus.shared.set_running(false);
        }
        let grace = Duration::from_secs_f64(self.config.end_grace);
        if let Some(apps) = &self.apps {
            if matches!(reason, EndReason::Action(_)) {
                let start = Instant::now();
                let mut progress = apps.begin_session_end(grace);
                session_info!("asked {} apps to close", progress.remaining);
                while progress.remaining > 0 && start.elapsed() < grace {
                    std::thread::sleep(Duration::from_millis(100));
                    progress = apps.end_progress();
                }
            }
            let progress = apps.terminate_remaining(grace);
            if progress.remaining > 0 {
                session_warn!("{} apps are still running", progress.remaining);
            }
            self.pipewire = None;
            apps.stop_worker();
            for thread in self.apps_threads.drain(..) {
                let _ = thread.join();
            }
        }
        for child in &mut self.autostarted {
            let _ = service::stop_group(child, Duration::from_secs_f64(self.config.stop_timeout));
        }
        let stop_timeout = Duration::from_secs_f64(self.config.stop_timeout);
        for service in self.services.iter_mut().rev() {
            service.wanted = false;
            service.stop(stop_timeout);
        }
        if let Some(mut child) = self.compositor.take() {
            if matches!(child.try_wait(), Ok(None)) {
                session_info!("stopping the compositor");
            }
            let (status, _) = service::stop_group(&mut child, COMPOSITOR_STOP_TIMEOUT);
            self.compositor_status = status.map(service::status_code);
        }
        if let EndReason::Action(action @ (EndSessionAction::Shutdown | EndSessionAction::Reboot)) =
            reason
            && let Some(bus) = &self.bus
        {
            match bus.shared.logind_act(action) {
                Ok(()) => session_info!("asked the system to {}", dbus::action_verb(action)),
                Err(error) => session_error!("cannot {}: {error}", dbus::action_verb(action)),
            }
        }
        self.apps_bus = None;
        if let Some(bus) = self.bus.take() {
            bus.close();
        }
        if let Some((mut child, _)) = self.session_bus.take() {
            let _ = service::stop_group(&mut child, Duration::from_secs(2));
        }
    }

    fn handle_client(&mut self, listener: &UnixListener) {
        let Ok((mut client, _)) = listener.accept() else {
            return;
        };
        let reply = match control::read_request(&mut client) {
            Err(error) => control::error(format!("bad request: {error}")),
            Ok(request) => {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.control(&request)
                })) {
                    Ok(reply) => reply,
                    Err(_) => {
                        // A request must never end the desktop session.
                        session_error!("control request failed");
                        control::error("request failed: an internal error")
                    }
                }
            }
        };
        control::send_reply(&mut client, &reply);
    }

    /// Answers a control request.
    pub fn control(&mut self, request: &serde_json::Value) -> serde_json::Value {
        let Some(object) = request.as_object() else {
            return control::error("a request is a JSON object");
        };
        let action = match object.get("action") {
            None => "status",
            Some(serde_json::Value::String(s)) => s.as_str(),
            Some(_) => return control::error("'action' and 'service' must be strings"),
        };
        let name = match object.get("service") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(_) => return control::error("'action' and 'service' must be strings"),
        };
        match action {
            "environment" => return self.accept_environment(object),
            "tablet" => {
                return control::error("tablet mode is HyperWM's setting desktop:tablet_mode now");
            }
            "rotation" => {
                return control::error(
                    "automatic rotation is HyperWM's setting desktop:auto_rotate now",
                );
            }
            _ => {}
        }
        let Some(name) = name.filter(|n| !n.is_empty()) else {
            if action != "status" {
                return control::error("name a service");
            }
            let services: Vec<serde_json::Value> =
                self.services.iter().map(Service::describe).collect();
            return serde_json::json!({"ok": true, "services": services});
        };
        let Some(index) = self.services.iter().position(|s| s.spec.name == name) else {
            let mut names: Vec<&str> = self.services.iter().map(|s| s.spec.name.as_str()).collect();
            names.sort_unstable();
            return serde_json::json!({"ok": false, "error": format!("no service named '{name}'"), "services": names});
        };
        let mut action = action.to_owned();
        if action == "toggle" {
            let s = &self.services[index];
            action = if s.running() || s.state == State::Waiting {
                "stop"
            } else {
                "start"
            }
            .into();
        }
        let stop_timeout = Duration::from_secs_f64(self.config.stop_timeout);
        if action == "stop" || action == "restart" {
            let s = &mut self.services[index];
            s.wanted = false;
            s.stop(stop_timeout);
            s.state = State::Stopped;
        }
        if action == "start" || action == "restart" {
            let s = &mut self.services[index];
            s.wanted = true;
            // A running service stays as it is on "start".
            if !s.running() {
                s.crashes.clear();
                s.state = State::Waiting;
                s.next_start = 0.0;
                let now = self.clock.now();
                self.start_due_services(now);
            }
        } else if action != "stop" && action != "status" {
            return control::error(format!("unknown action '{action}'"));
        }
        serde_json::json!({"ok": true, "service": self.services[index].describe()})
    }

    fn accept_environment(
        &mut self,
        request: &serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Value {
        let invalid = || {
            control::error("an environment report needs 'instance' and an 'env' of valid variables")
        };
        let Some(signature) = request
            .get("instance")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            return invalid();
        };
        let Some(map) = request.get("env").and_then(|v| v.as_object()) else {
            return invalid();
        };
        let mut reported = Env::new();
        for (key, value) in map {
            let Some(value) = value.as_str() else {
                return invalid();
            };
            if !env::valid_variable(key, value) {
                return invalid();
            }
            reported.insert(key.clone(), value.to_owned());
        }
        let signature = signature.to_owned();
        session_info!(
            "HyperWM instance {signature} reported its environment ({} variables, DISPLAY {})",
            reported.len(),
            reported.get("DISPLAY").map_or("unset", String::as_str)
        );
        self.reported_env.retain(|(s, _)| *s != signature);
        self.reported_env.push_back((signature.clone(), reported));
        while self.reported_env.len() > REPORTS_KEPT {
            self.reported_env.pop_front();
        }
        let current = self
            .instance
            .as_ref()
            .is_some_and(|i| i.signature == signature);
        if current {
            // The activation environment follows the report.
            self.activation_signature = None;
        }
        // Services that started without it start over with it.
        if current && self.fallback_signature.as_deref() == Some(signature.as_str()) {
            self.fallback_signature = None;
            let stop_timeout = Duration::from_secs_f64(self.config.stop_timeout);
            for service in &mut self.services {
                if service.running() {
                    session_info!(
                        "{}: restarting with the reported environment",
                        service.spec.name
                    );
                    service.stop(stop_timeout);
                    service.state = State::Waiting;
                    service.next_start = 0.0;
                }
            }
        }
        let now = self.clock.now();
        self.start_due_services(now);
        serde_json::json!({"ok": true})
    }
}

/// Serves the background apps' objects on HyperDE's connection and connects
/// their model to the bus.
fn serve_apps(apps: &Apps, bus: &Bus) -> Option<crate::apps::dbus::DbusSide> {
    use crate::apps::dbus::{AppsService, BusAddress, attach};
    use hyperde_dbus::app_state::AppStateServer;
    use hyperde_dbus::apps::AppsServer;
    let objects = bus.server().object_server();
    let served = objects
        .at(
            hyperde_dbus::APPS_PATH,
            AppsServer::new(AppsService::new(apps.clone())),
        )
        .and_then(|_| {
            objects.at(
                hyperde_dbus::APP_STATE_PATH,
                AppStateServer::new(AppsService::new(apps.clone())),
            )
        });
    drop(objects);
    if let Err(error) = served {
        session_warn!("cannot serve the background apps on the bus: {error}");
        return None;
    }
    match attach(
        apps,
        bus.server(),
        BusAddress::Address(bus.address().to_owned()),
    ) {
        Ok(side) => Some(side),
        Err(error) => {
            session_warn!("cannot connect the background apps to the bus: {error}");
            None
        }
    }
}

/// The session's state directory (`$XDG_STATE_HOME/hyperde`).
pub fn state_dir(login: &Env) -> PathBuf {
    let lookup = |name: &str| login.get(name).cloned();
    crate::config::xdg_dir(&lookup, "XDG_STATE_HOME", ".local/state").join("hyperde")
}

/// Runs the session (`hyperde` without a command): the runtime and state
/// directories, the log, the settings, then the loop.
pub fn run_session(source: Source, mode: Mode, login: Env) -> Result<i32, ConfigError> {
    let runtime = login.get("XDG_RUNTIME_DIR").cloned().unwrap_or_default();
    if runtime.is_empty() {
        return Err(ConfigError(
            "XDG_RUNTIME_DIR is not set; HyperDE needs the login session's runtime directory"
                .into(),
        ));
    }
    let state_dir = state_dir(&login);
    std::fs::create_dir_all(&state_dir)
        .map_err(|e| ConfigError(format!("{}: {e}", state_dir.display())))?;
    crate::session::log::rotate_logs(&state_dir, ["hyperde", "hyperwm", "autostart"]);
    let log_file = state_dir.join("hyperde.log");
    if let Err(error) = crate::session::log::init(Some(&log_file), crate::session::log::Level::Info)
    {
        eprintln!(
            "hyperde: cannot write its log in {}: {error}",
            state_dir.display()
        );
    }
    let root = env::install_root(&login);
    session_info!(
        "HyperDE {}, {} mode, components in {}",
        crate::config::VERSION,
        mode.name(),
        root.display()
    );

    match crate::config::write_skeleton(&source) {
        Ok(Some(path)) => session_info!("wrote the comments-only settings file {}", path.display()),
        Ok(None) => {}
        Err(error) => session_warn!("cannot write the comments-only settings file: {error}"),
    }
    let snapshot = source.evaluate(None);
    session_info!("settings from {}", source.main_file().display());
    for line in crate::config::failed_files(&snapshot) {
        session_warn!("{line}");
    }
    for line in crate::config::problems(&snapshot) {
        session_warn!("{line}");
    }
    let config = Config::from_snapshot(&snapshot);
    crate::session::log::rotate_logs(&state_dir, config.services.iter().map(|s| s.name.as_str()));
    if config.dev.enabled && config.dev.verbose {
        let _ = crate::session::log::init(Some(&log_file), crate::session::log::Level::Debug);
    }
    for (key, place) in &config.moved {
        session_warn!("{key} in the settings file has moved: {place}; it is ignored");
    }
    if config.dev.enabled {
        session_info!("developer options: {}", config.dev.to_json());
    }
    for (name, version) in components(&root) {
        session_info!("component {name} {version}");
    }
    let runtime_dir = PathBuf::from(runtime);
    let session = Session::new(source, snapshot, mode, login, runtime_dir, state_dir);
    Ok(session.run())
}

/// The component versions a build recorded
/// (`<root>/hyperde/share/hyperde/components`: `name version` lines, `#`
/// comments).
pub fn components(root: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(root.join("hyperde/share/hyperde/components")) else {
        return Vec::new();
    };
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut parts = l.splitn(2, char::is_whitespace);
            let name = parts.next()?.trim();
            let version = parts.next()?.trim();
            (!name.is_empty() && !version.is_empty()).then(|| (name.to_owned(), version.to_owned()))
        })
        .collect()
}

/// `hyperde --version`.
pub fn version_text(root: &Path) -> String {
    let mut lines = vec![format!("HyperDE {}", crate::config::VERSION)];
    lines.extend(
        components(root)
            .into_iter()
            .map(|(n, v)| format!("  {n} {v}")),
    );
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_quoted_as_shlex_quotes_them() {
        assert_eq!(shell_quote("/usr/bin/hyperde"), "/usr/bin/hyperde");
        assert_eq!(shell_quote("/opt/my dir/hyperde"), "'/opt/my dir/hyperde'");
        assert_eq!(shell_quote("it's"), "'it'\"'\"'s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn statuses_map_as_the_script_maps_them() {
        assert_eq!(exit_status(Some(0)), 0);
        assert_eq!(exit_status(Some(3)), 3);
        assert_eq!(exit_status(Some(-15)), 143);
        assert_eq!(exit_status(None), 1);
    }

    // test_hyperde.py PrefixTests.test_version_lists_the_components.
    #[test]
    fn test_version_lists_the_components() {
        let root =
            crate::session::test_dir().join(format!("hyperde-version-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listing = root.join("hyperde/share/hyperde");
        std::fs::create_dir_all(&listing).unwrap();
        std::fs::write(
            listing.join("components"),
            "# name version\nhyperwm v0.0.1 (abc1234)\nhyper-shell v0.0.1 (def5678)\n",
        )
        .unwrap();
        assert_eq!(
            version_text(&root),
            "HyperDE 0.0.1\n  hyperwm v0.0.1 (abc1234)\n  hyper-shell v0.0.1 (def5678)"
        );
        assert_eq!(version_text(&root.join("missing")), "HyperDE 0.0.1");
        let _ = std::fs::remove_dir_all(&root);
    }
}
