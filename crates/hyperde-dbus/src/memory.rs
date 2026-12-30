// HyperWM: org.hyperde.Memory1, the privileged helper
// of HyperDE's zram service on the system bus (docs/BACKGROUND.md sections 3.6
// and 3.9). polkit authorises its writes with the action
// org.hyperde.memory.configure (crates/hyperde-zram/data/zram/org.hyperde.memory.policy).
//
// Owner (fleet Picture and tools): unit hyperde-zram; docs/PICTURE.md.

//! `org.hyperde.Memory1`: zram's configuration and statistics, the session's
//! protected processes and its delegated cgroup subtree.
//!
//! Served by `hyperde-zram` as root at [`crate::MEMORY_PATH`] under
//! [`crate::MEMORY_BUS_NAME`] on the system bus. Read by HyperDE (whether
//! zram is up) and by HyperTK's Memory page.
//!
//! # The configuration dictionary
//!
//! `Config` returns it and `SetConfig` takes it. Keys (the type is exact;
//! a request with another type, an unknown key or an out-of-range value is
//! answered with `org.freedesktop.DBus.Error.InvalidArgs`):
//!
//! | Key | Type | Meaning |
//! |---|---|---|
//! | `size_percent` | `u` | zram's uncompressed size in percent of the RAM (1 to 200) |
//! | `size_bytes` | `t` | the same in bytes (64 MiB up to twice the RAM); `size_percent` and `size_bytes` exclude each other, and setting one replaces the other |
//! | `algorithm` | `s` | one of the kernel's `comp_algorithm` |
//! | `priority` | `i` | the swap priority (0 to 32767, above any swap on disk) |
//! | `writeback_device` | `s` | an unused block device for zram writeback, empty for none |
//! | `writeback_limit` | `t` | bytes written back per day (a multiple of 4096), 0 for no limit |
//! | `writeback_idle_seconds` | `u` | a page is written back when it has not been used for this long (0 marks pages in two rounds) |
//! | `writeback_interval_seconds` | `u` | how often idle pages are written back (60 to 86400) |
//! | `mem_limit_bytes` | `t` | caps the compressed memory, 0 for no cap |
//! | `swappiness` | `u` | `vm.swappiness` (0 to 200) |
//! | `page_cluster` | `u` | `vm.page-cluster` (0 to 31) |
//!
//! `SetConfig` merges the given keys onto the stored configuration, so a
//! request may carry only what changes. Its result dictionary holds
//! `applied` (b: the running system has the new configuration),
//! `next_boot` (b: swapoff was not possible, so the configuration was
//! stored and applies at the next boot) and, with `next_boot`, `reason`
//! (s).
//!
//! # The statistics dictionary
//!
//! `Stats` carries `mm_stat`'s fields by name (`orig_data_size`,
//! `compr_data_size`, `mem_used_total`, `mem_limit`, `mem_used_max`,
//! `same_pages`, `pages_compacted`, `huge_pages`, `huge_pages_since`) as
//! `t` (a field the kernel does not report is absent), `algorithms` (as, the
//! kernel's choices), `algorithm` (s, the one in use, empty when the device
//! is not set up), `disksize` (t), `ram_total` (t), `writeback_supported`
//! (b) and, with a writeback device, `bd_count`, `bd_reads` and `bd_writes`
//! (t, in 4096-byte blocks). New keys may be added; readers ignore keys
//! they do not know.
//!
//! # The delegated cgroup subtree
//!
//! `DelegateCgroup` is the privileged setup of docs/BACKGROUND.md section 7
//! ("Expected constraints") for a session without a systemd user manager:
//! the helper finds or creates the cgroup of the caller's login session,
//! enables the controllers `cpu`, `io` and `memory` in the `cgroup.subtree_control`
//! of every ancestor, sets `memory.low` to `max` on the ancestors and on the
//! delegated cgroup (a leaf's `memory.low` counts only up to what every
//! ancestor's allows; a hierarchy mounted with `memory_recursiveprot` needs
//! no more), hands the delegated cgroup's directory and its `cgroup.procs`,
//! `cgroup.subtree_control`, `cgroup.freeze` and `cgroup.kill` to the
//! caller's user, and moves the caller into it, with the caller's own
//! descendants of its user that shared its cgroup (a session that did not
//! wait for the answer has started its compositor meanwhile).
//!
//! When the caller sits in its login session's own cgroup of elogind's flat
//! layout (a top-level cgroup named by the session id, which elogind and
//! polkit read a process's session from), the delegated cgroup is its child
//! `/<session>/hyperde`, and the session cgroup's other processes (the display
//! manager's session process) move to the sibling leaf `/<session>/login`,
//! which stays root's: the session cgroup passes the controllers on only
//! while it holds no process itself, and every process stays in its session.
//! Elsewhere (a caller outside a login session's cgroup) it is
//! `/hyperde/user-<uid>/session-<id>`. The result dictionary holds:
//!
//! | Key | Type | Meaning |
//! |---|---|---|
//! | `path` | `s` | the delegated cgroup, as a path below the cgroup mount (`/3/hyperde`, or `/hyperde/user-1000/session-3`) |
//! | `created` | `b` | the helper created it (false: the caller's cgroup was already delegated to it, or an earlier call made it) |
//! | `moved` | `b` | the caller was moved into it (false: it was in it already) |
//! | `controllers` | `as` | the controllers the delegated cgroup has available for its children |
//! | `warnings` | `as` | what could not be done and is not fatal (a controller the kernel lacks, an ancestor that refused) |
//!
//! New keys may be added; readers ignore keys they do not know.
//!
//! # Authorisation
//!
//! `SetConfig` asks polkit for [`crate::MEMORY_POLKIT_ACTION`] on behalf of
//! the caller, with user interaction allowed. `Config`, `Stats` and
//! `Active` need none (they publish what `/sys/block/zram0` shows to
//! everyone). `ProtectProcesses` needs none either, because it only
//! accepts processes of the caller itself and its descendants; neither does
//! `DelegateCgroup`, which acts only for the caller's own user and process
//! and names the cgroup after them (the other processes it moves stay in
//! their session's cgroup, in a leaf the user is not given).
//!
//! # Threads
//!
//! `SetConfig`, `ProtectProcesses` and `DelegateCgroup` may take long (a swapoff, the wait
//! for a polkit dialog), so the served object runs them on a thread of
//! their own; the other calls and the connection's reader stay responsive
//! meanwhile.
//!
//! Signal: `ActiveChanged(b active)`. It is not paired with
//! `PropertiesChanged`; `Active` is declared with
//! `EmitsChangedSignal` false.

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use zbus::fdo;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedValue;

use crate::{MEMORY_INTERFACE, MEMORY_PATH};

/// What `hyperde-zram` implements. Every write validates its request and
/// asks polkit for `org.hyperde.memory.configure`.
pub trait MemoryHandler: Send + Sync + 'static {
    /// The configuration (module documentation).
    fn config(&self) -> fdo::Result<HashMap<String, OwnedValue>>;

    /// Writes the configuration into /etc and applies it (swapoff, reset,
    /// setup); when swapoff fails for lack of memory the new settings apply
    /// at the next boot, which the result says (`applied` b,
    /// `next_boot` b).
    fn set_config(
        &self,
        caller: Option<String>,
        config: HashMap<String, OwnedValue>,
    ) -> fdo::Result<HashMap<String, OwnedValue>>;

    /// The live statistics (module documentation).
    fn stats(&self) -> fdo::Result<HashMap<String, OwnedValue>>;

    /// Gives the session's compositor, shell and session manager (processes
    /// of the caller's user and session, validated) a moderately negative
    /// `oom_score_adj` (docs/BACKGROUND.md section 3.6, layer 5).
    fn protect_processes(&self, caller: Option<String>, pids: Vec<u32>) -> fdo::Result<()>;

    /// Delegates a cgroup subtree to the caller's session (module
    /// documentation, "The delegated cgroup subtree"). Additive since
    /// contract 1.5: a handler that does not offer it answers
    /// `NotSupported`.
    fn delegate_cgroup(&self, caller: Option<String>) -> fdo::Result<HashMap<String, OwnedValue>> {
        let _ = caller;
        Err(fdo::Error::NotSupported(
            "this helper does not delegate cgroups".into(),
        ))
    }

    /// Whether zram is set up and swapping (`Active` property).
    fn active(&self) -> bool;
}

/// The served object: forwards to a [`MemoryHandler`].
pub struct MemoryServer {
    handler: Arc<dyn MemoryHandler>,
}

impl MemoryServer {
    /// Serves `handler`.
    pub fn new(handler: impl MemoryHandler) -> MemoryServer {
        MemoryServer {
            handler: Arc::new(handler),
        }
    }

    /// Serves a handler that is shared with the caller (the daemon keeps a
    /// handle to read the state and to emit the signal).
    pub fn from_arc(handler: Arc<dyn MemoryHandler>) -> MemoryServer {
        MemoryServer { handler }
    }
}

/// What a worker thread hands back to the future that waits for it.
struct Slot<T> {
    result: Option<Option<T>>,
    waker: Option<Waker>,
}

/// Runs `f` on a thread of its own and resolves with its value, or `None`
/// when the thread could not be started or `f` panicked. The executor
/// thread of the connection stays free while `f` runs.
fn run_blocking<T, F>(f: F) -> impl Future<Output = Option<T>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let slot = Arc::new(Mutex::new(Slot {
        result: None,
        waker: None,
    }));
    let producer = Arc::clone(&slot);
    let spawned = std::thread::Builder::new()
        .name("hyperde-memory-call".into())
        .spawn(move || {
            let value = std::panic::catch_unwind(AssertUnwindSafe(f)).ok();
            let mut slot = producer.lock().unwrap_or_else(|e| e.into_inner());
            slot.result = Some(value);
            if let Some(waker) = slot.waker.take() {
                waker.wake();
            }
        });
    if spawned.is_err() {
        slot.lock().unwrap_or_else(|e| e.into_inner()).result = Some(None);
    }
    std::future::poll_fn(move |cx| {
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        match slot.result.take() {
            Some(value) => Poll::Ready(value),
            None => {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    })
}

#[zbus::interface(name = "org.hyperde.Memory1")]
impl MemoryServer {
    /// The configuration.
    #[zbus(out_args("config"))]
    fn config(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        self.handler.config()
    }

    /// Stores and applies a configuration (merged onto the stored one).
    #[zbus(out_args("result"))]
    async fn set_config(
        &self,
        #[zbus(header)] header: Header<'_>,
        config: HashMap<String, OwnedValue>,
    ) -> fdo::Result<HashMap<String, OwnedValue>> {
        let caller = crate::sender_of(&header);
        let handler = Arc::clone(&self.handler);
        run_blocking(move || handler.set_config(caller, config))
            .await
            .unwrap_or_else(|| Err(fdo::Error::Failed("the request's worker failed".into())))
    }

    /// The live statistics.
    #[zbus(out_args("stats"))]
    fn stats(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        self.handler.stats()
    }

    /// Protects processes of the caller against the OOM killer.
    async fn protect_processes(
        &self,
        #[zbus(header)] header: Header<'_>,
        pids: Vec<u32>,
    ) -> fdo::Result<()> {
        let caller = crate::sender_of(&header);
        let handler = Arc::clone(&self.handler);
        run_blocking(move || handler.protect_processes(caller, pids))
            .await
            .unwrap_or_else(|| Err(fdo::Error::Failed("the request's worker failed".into())))
    }

    /// Delegates a cgroup subtree to the caller's session.
    #[zbus(out_args("result"))]
    async fn delegate_cgroup(
        &self,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<HashMap<String, OwnedValue>> {
        let caller = crate::sender_of(&header);
        let handler = Arc::clone(&self.handler);
        run_blocking(move || handler.delegate_cgroup(caller))
            .await
            .unwrap_or_else(|| Err(fdo::Error::Failed("the request's worker failed".into())))
    }

    /// Whether zram is set up and swapping.
    #[zbus(property(emits_changed_signal = "false"))]
    fn active(&self) -> bool {
        self.handler.active()
    }

    /// zram came up or went away.
    #[zbus(signal)]
    pub async fn active_changed(emitter: &SignalEmitter<'_>, active: bool) -> zbus::Result<()>;
}

/// The client side.
#[zbus::proxy(
    interface = "org.hyperde.Memory1",
    default_service = "org.hyperde.Memory1",
    default_path = "/org/hyperde/Memory1",
    gen_blocking = true
)]
pub trait Memory {
    /// The configuration.
    fn config(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    /// Stores and applies a configuration.
    fn set_config(
        &self,
        config: &HashMap<String, OwnedValue>,
    ) -> zbus::Result<HashMap<String, OwnedValue>>;
    /// The live statistics.
    fn stats(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    /// Protects processes of the caller against the OOM killer.
    fn protect_processes(&self, pids: &[u32]) -> zbus::Result<()>;
    /// Delegates a cgroup subtree to the caller's session.
    fn delegate_cgroup(&self) -> zbus::Result<HashMap<String, OwnedValue>>;
    /// Whether zram is set up and swapping.
    #[zbus(property(emits_changed_signal = "false"))]
    fn active(&self) -> zbus::Result<bool>;
    /// zram came up or went away.
    #[zbus(signal)]
    fn active_changed(&self, active: bool) -> zbus::Result<()>;
}

/// Emits `ActiveChanged` from a blocking connection.
pub fn emit_active_changed(
    connection: &zbus::blocking::Connection,
    active: bool,
) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        MEMORY_PATH,
        MEMORY_INTERFACE,
        "ActiveChanged",
        &(active,),
    )
}
