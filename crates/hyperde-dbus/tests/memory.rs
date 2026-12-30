// Round trips of org.hyperde.Memory1 (server adapter and proxies) over a
// private message bus: a dbus-daemon this test starts itself (configuration
// and socket under CARGO_TARGET_TMPDIR) and stops by its PID. The user's
// buses are never contacted. Expected behaviour comes from the module
// documentation of hyperde_dbus::memory: the caller's unique name reaches the
// writes, errors keep their D-Bus names, the slow calls run on a thread of
// their own so that the reads stay responsive, `Active` is a property that
// does not emit PropertiesChanged and `ActiveChanged` is a signal.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyperde_dbus::memory::{MemoryHandler, MemoryProxyBlocking, MemoryServer, emit_active_changed};
use hyperde_dbus::zbus::blocking::connection;
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::zvariant::{OwnedValue, Value};
use hyperde_dbus::{MEMORY_BUS_NAME, MEMORY_PATH};

/// A private dbus-daemon, stopped (by its PID) on drop.
struct Bus {
    child: Child,
    address: String,
    dir: PathBuf,
}

impl Bus {
    fn start(tag: &str) -> Option<Bus> {
        let daemon = ["/usr/bin/dbus-daemon", "/bin/dbus-daemon"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.is_file())?;
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("hyperde-dbus-memory-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>system</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                dir.join("bus").display()
            ),
        )
        .unwrap();
        let mut child = Command::new(daemon)
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .arg("--print-address=1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        Some(Bus {
            child,
            address: line.trim().to_owned(),
            dir,
        })
    }

    fn connect(&self) -> connection::Builder<'static> {
        connection::Builder::address(self.address.as_str()).unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A call of `SetConfig`: the caller and the keys.
type SetCall = (Option<String>, Vec<String>);
/// A call of `ProtectProcesses`: the caller and the processes.
type ProtectCall = (Option<String>, Vec<u32>);

#[derive(Clone, Default)]
struct Memory {
    config_calls: Arc<Mutex<u32>>,
    set: Arc<Mutex<Vec<SetCall>>>,
    protected: Arc<Mutex<Vec<ProtectCall>>>,
    delegated: Arc<Mutex<Vec<Option<String>>>>,
    active: Arc<AtomicBool>,
    delay: Duration,
    panic_on_set: bool,
}

impl MemoryHandler for Memory {
    fn config(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        *self.config_calls.lock().unwrap() += 1;
        Ok(HashMap::from([(
            "size_percent".to_owned(),
            OwnedValue::from(50u32),
        )]))
    }

    fn set_config(
        &self,
        caller: Option<String>,
        config: HashMap<String, OwnedValue>,
    ) -> fdo::Result<HashMap<String, OwnedValue>> {
        if self.panic_on_set {
            panic!("a handler that panics");
        }
        std::thread::sleep(self.delay);
        let mut keys: Vec<String> = config.keys().cloned().collect();
        keys.sort();
        self.set.lock().unwrap().push((caller, keys.clone()));
        if config.contains_key("bad") {
            return Err(fdo::Error::InvalidArgs("no such key `bad`".into()));
        }
        if config.contains_key("denied") {
            return Err(fdo::Error::AccessDenied("not authorized".into()));
        }
        Ok(HashMap::from([
            ("applied".to_owned(), OwnedValue::from(true)),
            ("next_boot".to_owned(), OwnedValue::from(false)),
        ]))
    }

    fn stats(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        Ok(HashMap::from([(
            "orig_data_size".to_owned(),
            OwnedValue::from(4096u64),
        )]))
    }

    fn protect_processes(&self, caller: Option<String>, pids: Vec<u32>) -> fdo::Result<()> {
        self.protected.lock().unwrap().push((caller, pids.clone()));
        if pids.contains(&1) {
            return Err(fdo::Error::InvalidArgs("pid 1".into()));
        }
        Ok(())
    }

    fn delegate_cgroup(&self, caller: Option<String>) -> fdo::Result<HashMap<String, OwnedValue>> {
        self.delegated.lock().unwrap().push(caller);
        Ok(HashMap::from([
            (
                "path".to_owned(),
                OwnedValue::try_from(Value::from("/hyperde/user-1000/session-3")).unwrap(),
            ),
            ("created".to_owned(), OwnedValue::from(true)),
        ]))
    }

    fn active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }
}

fn serve(bus: &Bus, handler: Memory) -> hyperde_dbus::zbus::blocking::Connection {
    bus.connect()
        .name(MEMORY_BUS_NAME)
        .unwrap()
        .serve_at(MEMORY_PATH, MemoryServer::new(handler))
        .unwrap()
        .build()
        .unwrap()
}

fn dict<const N: usize>(items: [(&str, Value<'_>); N]) -> HashMap<String, OwnedValue> {
    items
        .into_iter()
        .map(|(k, v)| (k.to_owned(), OwnedValue::try_from(v).unwrap()))
        .collect()
}

#[test]
fn every_method_reaches_the_handler_with_the_callers_name() {
    let Some(bus) = Bus::start("methods") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let handler = Memory::default();
    let _server = serve(&bus, handler.clone());
    let client = bus.connect().build().unwrap();
    let proxy = MemoryProxyBlocking::new(&client).unwrap();
    let me = client.unique_name().unwrap().to_string();

    let config = proxy.config().unwrap();
    assert_eq!(u32::try_from(&config["size_percent"]).unwrap(), 50);
    assert_eq!(*handler.config_calls.lock().unwrap(), 1);

    let result = proxy
        .set_config(&dict([
            ("swappiness", Value::U32(100)),
            ("page_cluster", Value::U32(0)),
        ]))
        .unwrap();
    assert!(bool::try_from(&result["applied"]).unwrap());
    assert_eq!(
        *handler.set.lock().unwrap(),
        [(
            Some(me.clone()),
            vec!["page_cluster".to_owned(), "swappiness".to_owned()]
        )]
    );

    let stats = proxy.stats().unwrap();
    assert_eq!(u64::try_from(&stats["orig_data_size"]).unwrap(), 4096);

    proxy.protect_processes(&[10, 20]).unwrap();
    assert_eq!(
        *handler.protected.lock().unwrap(),
        [(Some(me.clone()), vec![10, 20])]
    );

    let delegated = proxy.delegate_cgroup().unwrap();
    assert_eq!(
        <&str>::try_from(&delegated["path"]).unwrap(),
        "/hyperde/user-1000/session-3"
    );
    assert!(bool::try_from(&delegated["created"]).unwrap());
    assert_eq!(*handler.delegated.lock().unwrap(), [Some(me)]);
}

// A handler that predates DelegateCgroup (contract 1.4) answers with the
// default body: NotSupported, which is an error and not a hang.
#[test]
fn a_handler_without_delegate_cgroup_says_so() {
    struct Old;
    impl MemoryHandler for Old {
        fn config(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
            Ok(HashMap::new())
        }
        fn set_config(
            &self,
            _: Option<String>,
            _: HashMap<String, OwnedValue>,
        ) -> fdo::Result<HashMap<String, OwnedValue>> {
            Ok(HashMap::new())
        }
        fn stats(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
            Ok(HashMap::new())
        }
        fn protect_processes(&self, _: Option<String>, _: Vec<u32>) -> fdo::Result<()> {
            Ok(())
        }
        fn active(&self) -> bool {
            false
        }
    }
    let Some(bus) = Bus::start("delegate-old") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let _server = bus
        .connect()
        .name(MEMORY_BUS_NAME)
        .unwrap()
        .serve_at(MEMORY_PATH, MemoryServer::new(Old))
        .unwrap()
        .build()
        .unwrap();
    let client = bus.connect().build().unwrap();
    let proxy = MemoryProxyBlocking::new(&client).unwrap();
    let e = proxy.delegate_cgroup().unwrap_err();
    assert!(e.to_string().contains("does not delegate"), "{e}");
}

#[test]
fn errors_keep_their_dbus_names() {
    let Some(bus) = Bus::start("errors") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let _server = serve(&bus, Memory::default());
    let client = bus.connect().build().unwrap();
    let proxy = MemoryProxyBlocking::new(&client).unwrap();
    let name = |e: hyperde_dbus::zbus::Error| match e {
        hyperde_dbus::zbus::Error::MethodError(name, _, _) => name.to_string(),
        hyperde_dbus::zbus::Error::FDO(f) => match *f {
            fdo::Error::InvalidArgs(_) => "org.freedesktop.DBus.Error.InvalidArgs".into(),
            fdo::Error::AccessDenied(_) => "org.freedesktop.DBus.Error.AccessDenied".into(),
            other => format!("{other:?}"),
        },
        other => format!("{other:?}"),
    };
    let e = proxy
        .set_config(&dict([("bad", Value::U32(1))]))
        .unwrap_err();
    assert_eq!(name(e), "org.freedesktop.DBus.Error.InvalidArgs");
    let e = proxy
        .set_config(&dict([("denied", Value::U32(1))]))
        .unwrap_err();
    assert_eq!(name(e), "org.freedesktop.DBus.Error.AccessDenied");
    let e = proxy.protect_processes(&[1]).unwrap_err();
    assert_eq!(name(e), "org.freedesktop.DBus.Error.InvalidArgs");
}

#[test]
fn a_handler_that_panics_is_an_error_not_a_hang() {
    let Some(bus) = Bus::start("panic") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let _server = serve(
        &bus,
        Memory {
            panic_on_set: true,
            ..Memory::default()
        },
    );
    let client = bus.connect().build().unwrap();
    let proxy = MemoryProxyBlocking::new(&client).unwrap();
    let e = proxy.set_config(&dict([])).unwrap_err();
    assert!(e.to_string().contains("worker failed"), "{e}");
    // The service still answers.
    assert!(proxy.stats().is_ok());
}

#[test]
fn a_slow_write_does_not_hold_up_the_reads() {
    let Some(bus) = Bus::start("slow") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let _server = serve(
        &bus,
        Memory {
            delay: Duration::from_millis(1000),
            ..Memory::default()
        },
    );
    let client = bus.connect().build().unwrap();
    let writer = {
        let connection = client.clone();
        std::thread::spawn(move || {
            MemoryProxyBlocking::new(&connection)
                .unwrap()
                .set_config(&dict([]))
        })
    };
    std::thread::sleep(Duration::from_millis(150));
    let proxy = MemoryProxyBlocking::new(&client).unwrap();
    let started = Instant::now();
    proxy.stats().unwrap();
    proxy.config().unwrap();
    let _ = proxy.active().unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(600),
        "{:?}",
        started.elapsed()
    );
    assert!(writer.join().unwrap().is_ok());
}

#[test]
fn active_is_a_property_and_active_changed_a_signal() {
    let Some(bus) = Bus::start("active") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let handler = Memory::default();
    let server = serve(&bus, handler.clone());
    let client = bus.connect().build().unwrap();
    let proxy = MemoryProxyBlocking::new(&client).unwrap();
    assert!(!proxy.active().unwrap());
    handler.active.store(true, Ordering::SeqCst);
    // No PropertiesChanged is promised, so the value is read again each time.
    assert!(proxy.active().unwrap());

    let mut signals = proxy.receive_active_changed().unwrap();
    emit_active_changed(&server, true).unwrap();
    let signal = signals.next().unwrap();
    assert!(*signal.args().unwrap().active());
    emit_active_changed(&server, false).unwrap();
    let signal = signals.next().unwrap();
    assert!(!*signal.args().unwrap().active());
}

#[test]
fn the_names_are_the_documented_ones() {
    assert_eq!(MEMORY_BUS_NAME, "org.hyperde.Memory1");
    assert_eq!(MEMORY_PATH, "/org/hyperde/Memory1");
    assert_eq!(hyperde_dbus::MEMORY_INTERFACE, "org.hyperde.Memory1");
    assert_eq!(
        hyperde_dbus::MEMORY_POLKIT_ACTION,
        "org.hyperde.memory.configure"
    );
}
