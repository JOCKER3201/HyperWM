// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The zram service's state and the handler
// of org.hyperde.Memory1 (docs/BACKGROUND.md section 3.9). Every write is
// authorised by polkit and validated; a planned resize does not turn the
// background state off, so `Active` stays true while the device is swapped
// off and set up again.

//! The zram service and the helper `org.hyperde.Memory1`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hyperde_dbus::memory::{MemoryHandler, MemoryServer, emit_active_changed};
use hyperde_dbus::{MEMORY_BUS_NAME, MEMORY_PATH, MEMORY_POLKIT_ACTION};
use zbus::blocking::{Connection, connection};
use zbus::fdo;
use zbus::zvariant::OwnedValue;

use super::authority::Authority;
use super::config::{ConfigError, ConfigPatch, ZramConfig};
use super::delegate;
use super::kernel::{self, Zram};
use super::log;
use super::protect;
use super::setup::{self, Converged, SetupError};
use super::system::System;
use super::validate::{self, Facts};
use super::writeback::{Event, Writeback};

/// How often the service looks at the device and runs what is due.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// How long a `DelegateCgroup` call waits for one that is under way. A
/// delegation takes milliseconds; one that hangs (a cgroup write the kernel
/// does not finish) must not hold every later login behind it until the
/// caller's method timeout, without a word in the log.
pub const DELEGATION_LOCK_WAIT: Duration = Duration::from_secs(3);

/// Reads the configuration file; a missing file is the default
/// configuration.
pub fn load_config(sys: &System, path: &str) -> Result<ZramConfig, ConfigError> {
    match sys.fs.read_to_string(path) {
        Ok(text) => {
            ZramConfig::parse(&text).map_err(|e| ConfigError(format!("{path} is not valid: {e}")))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ZramConfig::default()),
        Err(e) => Err(ConfigError(format!("{path} cannot be read: {e}"))),
    }
}

type Sink = Box<dyn Fn(bool) + Send + Sync>;

struct Work {
    writeback: Writeback,
}

struct Inner {
    system: System,
    authority: Arc<dyn Authority>,
    config_path: String,
    /// Held while a request or a setup changes the device; the writeback
    /// rounds wait for it.
    work: Mutex<Work>,
    /// A planned resize is under way: the device is off for a moment and
    /// comes back.
    resizing: AtomicBool,
    /// What was last announced (`None`: nothing yet).
    announced: Mutex<Option<bool>>,
    sink: Mutex<Option<Sink>>,
    /// Held while a cgroup is delegated: two calls of one user would
    /// otherwise create and prune each other's cgroups.
    cgroups: Mutex<()>,
    /// The delegation under way: since when, and for which process.
    delegating: Mutex<Option<(Instant, u32)>>,
    started: Instant,
}

/// The service: cheap to clone, shared by the bus and the monitor.
#[derive(Clone)]
pub struct MemoryService {
    inner: Arc<Inner>,
}

/// Clears `resizing` when a resize ends, however it ends.
struct Resizing<'a>(&'a AtomicBool);

impl<'a> Resizing<'a> {
    fn begin(flag: &'a AtomicBool) -> Resizing<'a> {
        flag.store(true, Ordering::SeqCst);
        Resizing(flag)
    }
}

impl Drop for Resizing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The lock, if it comes free within `wait`.
fn lock_within<T>(m: &Mutex<T>, wait: Duration) -> Option<MutexGuard<'_, T>> {
    let deadline = Instant::now() + wait;
    loop {
        match m.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Clears the record of the delegation under way, however the call ends.
struct Delegating<'a>(&'a Mutex<Option<(Instant, u32)>>);

impl Drop for Delegating<'_> {
    fn drop(&mut self) {
        *lock(self.0) = None;
    }
}

impl MemoryService {
    /// A service on `system` that asks `authority` and keeps its
    /// configuration in `config_path`.
    pub fn new(
        system: System,
        authority: Arc<dyn Authority>,
        config_path: impl Into<String>,
    ) -> MemoryService {
        MemoryService {
            inner: Arc::new(Inner {
                system,
                authority,
                config_path: config_path.into(),
                work: Mutex::new(Work {
                    writeback: Writeback::default(),
                }),
                resizing: AtomicBool::new(false),
                announced: Mutex::new(None),
                sink: Mutex::new(None),
                cgroups: Mutex::new(()),
                delegating: Mutex::new(None),
                started: Instant::now(),
            }),
        }
    }

    /// Where `Active` changes are announced (the daemon emits the signal).
    pub fn set_signal_sink(&self, sink: impl Fn(bool) + Send + Sync + 'static) {
        *lock(&self.inner.sink) = Some(Box::new(sink));
    }

    /// Stops announcing: drops what the sink holds (the connection).
    pub fn clear_signal_sink(&self) {
        *lock(&self.inner.sink) = None;
    }

    fn now(&self) -> u64 {
        self.inner.started.elapsed().as_secs()
    }

    /// Sets zram up from the stored configuration (what the daemon does at
    /// its start, and `hyperde-zram setup`): nothing happens when it already
    /// runs as configured.
    pub fn start(&self) -> Result<Converged, SetupError> {
        let mut work = lock(&self.inner.work);
        let config = load_config(&self.inner.system, &self.inner.config_path)
            .map_err(|e| SetupError::Invalid(e.0));
        let result = config.and_then(|c| setup::converge(&self.inner.system, None, &c));
        work.writeback.reset(self.now());
        drop(work);
        self.refresh_active();
        result
    }

    /// Whether zram is set up and swapping (a resize counts as swapping).
    pub fn is_active(&self) -> bool {
        self.inner.resizing.load(Ordering::SeqCst) || Zram::new(&*self.inner.system.fs).swapping()
    }

    /// Announces a change of [`MemoryService::is_active`]: the first look
    /// only records it.
    pub fn refresh_active(&self) {
        let active = self.is_active();
        let changed = {
            let mut announced = lock(&self.inner.announced);
            let previous = announced.replace(active);
            previous.is_some_and(|p| p != active)
        };
        if changed {
            log::info(&format!(
                "zram is {}",
                if active { "active" } else { "not active" }
            ));
            if let Some(sink) = &*lock(&self.inner.sink) {
                sink(active);
            }
        }
    }

    /// One look at the device: announces a change of state and runs the
    /// writeback round that is due.
    pub fn poll(&self) {
        self.refresh_active();
        // A request that changes the device holds the lock; the round waits
        // for the next poll.
        let Ok(mut work) = self.inner.work.try_lock() else {
            return;
        };
        let Ok(config) = load_config(&self.inner.system, &self.inner.config_path) else {
            return;
        };
        let events = work.writeback.tick(&self.inner.system, &config, self.now());
        for event in events {
            if matches!(event, Event::WrittenBack | Event::AgeMarkingUnsupported) {
                log::info(&format!("writeback: {event:?}"));
            }
        }
    }

    fn result_dict(applied: bool, deferred: Option<String>) -> HashMap<String, OwnedValue> {
        let mut d = HashMap::new();
        d.insert("applied".to_owned(), OwnedValue::from(applied));
        d.insert("next_boot".to_owned(), OwnedValue::from(deferred.is_some()));
        if let Some(reason) = deferred {
            d.insert(
                "reason".to_owned(),
                OwnedValue::try_from(zbus::zvariant::Value::from(reason)).expect("a string"),
            );
        }
        d
    }
}

fn invalid(e: ConfigError) -> fdo::Error {
    fdo::Error::InvalidArgs(e.0)
}

impl MemoryHandler for MemoryService {
    fn config(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        load_config(&self.inner.system, &self.inner.config_path)
            .map(|c| c.to_dict())
            .map_err(|e| fdo::Error::Failed(e.0))
    }

    fn set_config(
        &self,
        caller: Option<String>,
        config: HashMap<String, OwnedValue>,
    ) -> fdo::Result<HashMap<String, OwnedValue>> {
        let Some(caller) = caller else {
            return Err(fdo::Error::AccessDenied("the request has no sender".into()));
        };
        let patch = ConfigPatch::from_dict(&config).map_err(invalid)?;
        // polkit comes before anything that looks at the machine, and
        // before the lock: an open dialog must not block other callers.
        if !self
            .inner
            .authority
            .is_authorized(&caller, MEMORY_POLKIT_ACTION)?
        {
            return Err(fdo::Error::AccessDenied(format!(
                "not authorized for {MEMORY_POLKIT_ACTION}"
            )));
        }

        let sys = &self.inner.system;
        let mut work = lock(&self.inner.work);
        let old = load_config(sys, &self.inner.config_path).map_err(|e| fdo::Error::Failed(e.0))?;
        let new = patch.apply(&old);
        new.check().map_err(invalid)?;
        // The algorithms and the writeback support are known once the module
        // is loaded; applying the configuration would load it anyway.
        setup::ensure_device(sys).map_err(|e| fdo::Error::Failed(e.to_string()))?;
        let facts = Facts::gather(&*sys.fs).map_err(invalid)?;
        validate::validate(&*sys.fs, &new, &facts).map_err(invalid)?;

        let changed = new != old;
        if changed {
            sys.fs
                .write_atomic(&self.inner.config_path, &new.to_text(), 0o644)
                .map_err(|e| {
                    fdo::Error::Failed(format!("{} cannot be written: {e}", self.inner.config_path))
                })?;
        }
        let converged = {
            let swapping = Zram::new(&*sys.fs).swapping();
            // While the device is off for the resize it is still "active":
            // the background state stays on (docs/BACKGROUND.md section 3.9).
            let _resizing = swapping.then(|| Resizing::begin(&self.inner.resizing));
            setup::converge(sys, Some(&old), &new)
        };
        let outcome = match converged {
            Ok(Converged::Applied(report)) => {
                for w in &report.warnings {
                    log::warn(w);
                }
                work.writeback.reset(self.now());
                Ok(Self::result_dict(true, None))
            }
            Ok(Converged::Deferred(reason)) => {
                log::warn(&format!(
                    "the new configuration applies at the next boot: {reason}"
                ));
                Ok(Self::result_dict(false, Some(reason)))
            }
            Err(error) => {
                log::error(&error.to_string());
                if changed
                    && let Err(e) =
                        sys.fs
                            .write_atomic(&self.inner.config_path, &old.to_text(), 0o644)
                {
                    log::error(&format!(
                        "the previous configuration could not be restored: {e}"
                    ));
                }
                Err(match error {
                    SetupError::Invalid(m) => fdo::Error::InvalidArgs(m),
                    other => fdo::Error::Failed(other.to_string()),
                })
            }
        };
        drop(work);
        self.refresh_active();
        outcome
    }

    fn stats(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        let zram = Zram::new(&*self.inner.system.fs);
        kernel::stats_dict(&zram).map_err(|e| fdo::Error::Failed(format!("statistics: {e}")))
    }

    fn protect_processes(&self, caller: Option<String>, pids: Vec<u32>) -> fdo::Result<()> {
        let Some(caller) = caller else {
            return Err(fdo::Error::AccessDenied("the request has no sender".into()));
        };
        let credentials = self.inner.authority.credentials(&caller)?;
        protect::protect(&*self.inner.system.fs, credentials, &pids)
    }

    fn delegate_cgroup(&self, caller: Option<String>) -> fdo::Result<HashMap<String, OwnedValue>> {
        let Some(caller) = caller else {
            return Err(fdo::Error::AccessDenied("the request has no sender".into()));
        };
        let credentials = self.inner.authority.credentials(&caller)?;
        let Some(_one_at_a_time) = lock_within(&self.inner.cgroups, DELEGATION_LOCK_WAIT) else {
            let holder = *lock(&self.inner.delegating);
            let message = match holder {
                Some((since, pid)) => format!(
                    "the delegation for process {pid} has been under way for {} s",
                    since.elapsed().as_secs()
                ),
                None => "another delegation is under way".to_owned(),
            };
            log::warn(&format!(
                "no cgroup delegated to user {} (process {}): {message}",
                credentials.uid, credentials.pid
            ));
            return Err(fdo::Error::Failed(message));
        };
        *lock(&self.inner.delegating) = Some((Instant::now(), credentials.pid));
        let _clear = Delegating(&self.inner.delegating);
        // Logged before the cgroup writes, so that one the kernel does not
        // finish shows as a start without an end.
        log::info(&format!(
            "delegating a cgroup to user {} (process {})",
            credentials.uid, credentials.pid
        ));
        match delegate::delegate(&*self.inner.system.fs, credentials) {
            Ok(done) => {
                log::info(&format!(
                    "cgroup {} is delegated to user {} (process {}{}{})",
                    done.path,
                    credentials.uid,
                    credentials.pid,
                    if done.created { ", created" } else { "" },
                    if done.moved { ", moved into it" } else { "" },
                ));
                for warning in &done.warnings {
                    log::warn(&format!("delegating {}: {warning}", done.path));
                }
                Ok(done.to_dict())
            }
            Err(error) => {
                log::warn(&format!(
                    "no cgroup delegated to user {} (process {}): {error}",
                    credentials.uid, credentials.pid
                ));
                Err(error)
            }
        }
    }

    fn active(&self) -> bool {
        self.is_active()
    }
}

/// The service on the bus, and the monitor thread that watches the device.
pub struct Serving {
    connection: Connection,
    service: MemoryService,
    stop: mpsc::Sender<()>,
    monitor: Option<JoinHandle<()>>,
}

impl Serving {
    /// The connection the helper is served on.
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Stops the monitor and drops the name.
    pub fn stop(mut self) {
        self.shutdown();
    }

    /// Blocks until the monitor ends (it never does while the service
    /// runs).
    pub fn wait(mut self) {
        if let Some(monitor) = self.monitor.take() {
            let _ = monitor.join();
        }
    }

    fn shutdown(&mut self) {
        let _ = self.stop.send(());
        if let Some(monitor) = self.monitor.take() {
            let _ = monitor.join();
        }
        // The sink holds the connection and the connection holds the
        // service: without this the bus name would never be released.
        self.service.clear_signal_sink();
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Serves `service` as `org.hyperde.Memory1` on the bus `builder` connects
/// to, and starts the monitor that announces `Active` changes and runs the
/// writeback rounds.
pub fn serve(
    builder: connection::Builder<'static>,
    service: &MemoryService,
) -> zbus::Result<Serving> {
    serve_with_interval(builder, service, POLL_INTERVAL)
}

/// [`serve`] with another interval between two looks at the device.
pub fn serve_with_interval(
    builder: connection::Builder<'static>,
    service: &MemoryService,
    interval: Duration,
) -> zbus::Result<Serving> {
    let connection = builder
        .name(MEMORY_BUS_NAME)?
        // The name is not given away, and not taken from another owner.
        .allow_name_replacements(false)
        .replace_existing_names(false)
        .serve_at(
            MEMORY_PATH,
            MemoryServer::from_arc(Arc::new(service.clone())),
        )?
        .build()?;
    // `build` does not fail when the name is taken (the bus answers `Exists`
    // and zbus does not look at the answer): check who owns it.
    let owner = zbus::blocking::fdo::DBusProxy::new(&connection)?
        .get_name_owner(zbus::names::BusName::try_from(MEMORY_BUS_NAME)?)?;
    if connection.unique_name().map(|n| n.as_str()) != Some(owner.as_str()) {
        return Err(zbus::Error::NameTaken);
    }
    let announcer = connection.clone();
    service.set_signal_sink(move |active| {
        if let Err(e) = emit_active_changed(&announcer, active) {
            log::warn(&format!("ActiveChanged could not be sent: {e}"));
        }
    });
    let (stop, stopped) = mpsc::channel();
    let monitored = service.clone();
    let monitor = std::thread::Builder::new()
        .name("hyperde-zram-monitor".into())
        .spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(interval) {
                monitored.poll();
            }
        })
        .map_err(zbus::Error::from)?;
    Ok(Serving {
        connection,
        service: service.clone(),
        stop,
        monitor: Some(monitor),
    })
}
