// HyperWM: `exec` through HyperDE's `Launch`
// (docs/BACKGROUND.md sections 3.5, 3.6 and 4). BSD-3-Clause, as the rest of
// the compositor.
//
// Owner (fleet Picture and tools): unit hidden-windows; docs/PICTURE.md
// section "Hidden windows".
//
// While HyperDE owns its bus name on the session bus, `exec` and `execr`
// (every command the executor spawns: the executor's raw process spawn) call its `org.hyperde.Apps.LaunchCommand` with the command
// line and the environment the executor would give the child, so that the
// command runs in a leaf cgroup of its own; the process id HyperDE returns is
// the command's, as the executor's own spawn returns it. When the call fails
// (HyperDE gone, an error, the timeout) the executor spawns the command as
// command itself. Standalone HyperWM spawns the command itself and never touches
// the bus.
//
// Which bus: a HyperDE session sets `HYPERDE_SOCKET` in the compositor's
// environment (docs/PICTURE.md section 9); only then, and only in a running
// compositor (`Compositor::initialized`: never a test's configuration-only
// one), is the session bus (`DBUS_SESSION_BUS_ADDRESS`) asked whether HyperDE
// owns its name, and the name is checked before every call, so that the call
// never starts HyperDE through D-Bus activation. Tests point it at a private
// bus with `set_bus_address`.
//
// The out-of-memory score (docs/BACKGROUND.md section 3.6, layer 5): HyperDE
// gives the compositor a negative `oom_score_adj`, which children inherit;
// a command the executor spawns itself starts with 0 again
// (`reset_oom_score_in_child`), as HyperDE's `Launch` does for its own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use hyperde_dbus::apps::AppsProxyBlocking;
use zbus::zvariant::Value;

use crate::log;

/// Where `LaunchCommand` is called: HyperDE's bus name, the apps object and
/// its interface.
pub const LAUNCH_DESTINATION: (&str, &str, &str) = (
    hyperde_dbus::SESSION_MANAGER_BUS_NAME,
    hyperde_dbus::APPS_PATH,
    hyperde_dbus::APPS_INTERFACE,
);

/// How long `exec` waits for HyperDE's answer before it spawns the command
/// itself.
// The executor would answer with the child's process id at once; the call to HyperDE blocks the compositor for at most this long.
pub const LAUNCH_TIMEOUT: Duration = Duration::from_secs(2);

/// The environment variable a HyperDE session sets for the compositor.
pub const HYPERDE_SESSION_ENV: &str = "HYPERDE_SOCKET";

thread_local! {
    // Never dropped at thread exit (docs/CONVENTIONS.md section 5); `reset` drops the connection at teardown.
    static CONNECTION: RefCell<Option<zbus::blocking::Connection>> = const { RefCell::new(None) };
    /// A bus address in place of the session bus (tests).
    static BUS_ADDRESS: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Points `exec` at the bus `address` instead of the session bus, also
/// outside a HyperDE session (tests: a private bus); `None` goes back to the
/// session bus of a HyperDE session.
pub fn set_bus_address(address: Option<String>) {
    reset();
    BUS_ADDRESS.with(|a| *a.borrow_mut() = address);
}

/// Drops the bus connection (teardown).
pub fn reset() {
    let old = CONNECTION.with(|c| c.borrow_mut().take());
    drop(old);
}

/// The bus to ask, when there is one: the test bus, or the session bus of a
/// HyperDE session.
fn connection() -> Option<zbus::blocking::Connection> {
    if let Some(c) = CONNECTION.with(|c| c.borrow().clone()) {
        return Some(c);
    }
    let address = BUS_ADDRESS.with(|a| a.borrow().clone());
    let builder = match address {
        Some(address) => zbus::blocking::connection::Builder::address(address.as_str()),
        None => {
            // Only the compositor of a HyperDE session asks the session bus (never a test's configuration-only one).
            let running = crate::compositor::G_COMPOSITOR
                .try_pin()
                .is_some_and(|c| c.initialized.get());
            if !running || std::env::var_os(HYPERDE_SESSION_ENV).is_none() {
                return None;
            }
            zbus::blocking::connection::Builder::session()
        }
    };
    let built = builder.and_then(|b| b.method_timeout(LAUNCH_TIMEOUT).build());
    match built {
        Ok(c) => {
            CONNECTION.with(|slot| *slot.borrow_mut() = Some(c.clone()));
            Some(c)
        }
        Err(e) => {
            log!(Debug, "exec: no session bus for HyperDE's Launch: {}", e);
            None
        }
    }
}

/// Whether HyperDE owns its bus name now.
fn hyperde_running(connection: &zbus::blocking::Connection) -> bool {
    let Ok(proxy) = zbus::blocking::fdo::DBusProxy::new(connection) else {
        return false;
    };
    let Ok(name) = zbus::names::BusName::try_from(LAUNCH_DESTINATION.0) else {
        return false;
    };
    proxy.name_has_owner(name).unwrap_or(false)
}

/// Runs `command` through HyperDE's `LaunchCommand` with `environment`
/// (`KEY=VALUE` entries for the child) while HyperDE runs; returns the
/// process id it started, `None` when the executor spawns the command itself
/// (no HyperDE session, HyperDE not running, a failed call).
pub fn launch_command(command: &str, environment: &[(String, String)]) -> Option<u64> {
    let connection = connection()?;
    if !hyperde_running(&connection) {
        return None;
    }
    let proxy = match AppsProxyBlocking::new(&connection) {
        Ok(p) => p,
        Err(e) => {
            log!(Debug, "exec: HyperDE's apps object: {}", e);
            return None;
        }
    };
    let entries: Vec<String> = environment
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    if !entries.is_empty() {
        options.insert("environment", Value::from(entries));
    }
    match proxy.launch_command(command, "", options) {
        Ok(pid) => {
            log!(
                Debug,
                "[executor] HyperDE started {} with pid {}",
                command,
                pid
            );
            Some(u64::from(pid))
        }
        Err(e) => {
            log!(
                Warn,
                "exec: HyperDE's LaunchCommand failed ({}); spawning {} directly",
                e,
                command
            );
            // A broken connection is opened again next time.
            reset();
            None
        }
    }
}

/// Whether a child the executor spawns has to set its `oom_score_adj` back
/// to 0: the compositor's own is negative (HyperDE's privileged helper
/// lowered it), and children inherit it.
pub fn reset_oom_score_in_child() -> bool {
    std::fs::read_to_string("/proc/self/oom_score_adj")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .is_some_and(|v| v < 0)
}
