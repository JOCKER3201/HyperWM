// The processes with a PipeWire node of
// their own (docs/BACKGROUND.md section 3.5: such an app is spared from the
// processor cap, as App Nap spares an audible app; a camera or screen-sharing
// stream is a node of its client too). A thread of HyperDE follows the
// PipeWire registry through hypertk-pipewire (PipeWire 1.6.12's native
// protocol): nodes name their client (`client.id`), and clients carry the
// process id (`pipewire.sec.pid`, set by the daemon from the socket's
// credentials, or `application.process.id`).
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! PipeWire nodes per process.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hypertk_pipewire::{ConnectOptions, Core, Global, ObjectType, RegistryEvent};

use super::Apps;

/// The process ids with a node, from the registry's globals: every node's
/// `client.id` (or its own `application.process.id`) resolved through the
/// clients' `pipewire.sec.pid` or `application.process.id`.
pub fn node_pids(globals: &[Global]) -> HashSet<u32> {
    let pid_of = |g: &Global| {
        g.props
            .get("pipewire.sec.pid")
            .or_else(|| g.props.get("application.process.id"))
            .and_then(|p| p.parse::<u32>().ok())
            .filter(|p| *p != 0)
    };
    let clients: HashMap<u32, u32> = globals
        .iter()
        .filter(|g| g.object_type == ObjectType::Client)
        .filter_map(|g| Some((g.id, pid_of(g)?)))
        .collect();
    globals
        .iter()
        .filter(|g| g.object_type == ObjectType::Node)
        .filter_map(|g| {
            g.props
                .get("application.process.id")
                .and_then(|p| p.parse::<u32>().ok())
                .or_else(|| {
                    let client: u32 = g.props.get("client.id")?.parse().ok()?;
                    clients.get(&client).copied()
                })
        })
        .collect()
}

/// A running watcher; dropping it stops the thread at its next wake-up.
pub struct PipewireWatch {
    stop: Arc<AtomicBool>,
}

impl Drop for PipewireWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts a thread that connects to PipeWire with `options` and keeps
/// [`Apps::set_pipewire_pids`] current; without a daemon it retries every
/// 30 s.
pub fn watch(apps: Apps, options: ConnectOptions) -> std::io::Result<PipewireWatch> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("hyperde-pipewire".into())
        .spawn(move || run(apps, options, flag))?;
    Ok(PipewireWatch { stop })
}

fn run(apps: Apps, options: ConnectOptions, stop: Arc<AtomicBool>) {
    let Ok(event_loop) = hypertk_core::EventLoop::new_without_signals() else {
        return;
    };
    while !stop.load(Ordering::Relaxed) {
        let core = match Core::connect(&options) {
            Ok(core) => core,
            Err(_) => {
                sleep_unless_stopped(&stop, Duration::from_secs(30));
                continue;
            }
        };
        let registry = core.registry();
        let dirty = Rc::new(RefCell::new(true));
        let mark = dirty.clone();
        let _subscription = registry.subscribe(move |event| {
            if matches!(
                event,
                RegistryEvent::Added(_) | RegistryEvent::Removed(_) | RegistryEvent::Synced
            ) {
                *mark.borrow_mut() = true;
            }
        });
        while core.is_connected() && !stop.load(Ordering::Relaxed) {
            if event_loop.dispatch(Some(Duration::from_secs(1))).is_err() {
                break;
            }
            if std::mem::replace(&mut *dirty.borrow_mut(), false) && registry.is_synced() {
                apps.set_pipewire_pids(node_pids(&registry.globals()));
            }
        }
        apps.set_pipewire_pids(std::iter::empty());
        core.disconnect();
    }
}

fn sleep_unless_stopped(stop: &AtomicBool, total: Duration) {
    let step = Duration::from_millis(500);
    let mut slept = Duration::ZERO;
    while slept < total && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(step);
        slept += step;
    }
}
