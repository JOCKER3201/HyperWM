// Round trips of org.hyperde.Apps, org.hyperde.AppState and
// org.hyperde.Shell.MemoryDialog over a private message bus: a dbus-daemon
// this test starts itself (configuration and socket under
// CARGO_TARGET_TMPDIR) and stops by its PID, as tests/bus.rs does. The
// user's session bus is never contacted. Expected behaviour comes from the
// crate documentation and docs/BACKGROUND.md section 4: the caller's unique
// name and the options reach the handler, the signals reach the proxies,
// and a handler without `thaw` answers NotSupported.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyperde_dbus::app_state::{self, AppStateHandler, AppStateProxyBlocking, AppStateServer};
use hyperde_dbus::apps::{self, AppEntry, AppsHandler, AppsProxyBlocking, AppsServer};
use hyperde_dbus::memory_dialog::{
    self, MemoryDialogHandler, MemoryDialogProxyBlocking, MemoryDialogServer, MemoryDialogSignal,
};
use hyperde_dbus::zbus::blocking::{Connection, connection};
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::zvariant::{OwnedValue, Value};
use hyperde_dbus::{
    APP_STATE_PATH, APPS_PATH, MEMORY_DIALOG_PATH, SESSION_MANAGER_BUS_NAME, SHELL_BUS_NAME,
};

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
            .join(format!("hyperde-dbus-apps-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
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

/// What `Launch` received: (caller, desktop id, token, action, uris, new window).
type Launched = (
    Option<String>,
    String,
    String,
    Option<String>,
    Vec<String>,
    bool,
);

/// A shared log of records.
type Log<T> = Arc<Mutex<Vec<T>>>;

#[derive(Clone, Default)]
struct FakeApps {
    launched: Arc<Mutex<Vec<Launched>>>,
    commands: Log<(String, Vec<String>)>,
    stopped: Arc<Mutex<Vec<String>>>,
}

fn entry(app_id: &str, memory: u64) -> AppEntry {
    let mut props = HashMap::new();
    props.insert("memory".to_owned(), OwnedValue::from(memory));
    props.insert("background".to_owned(), OwnedValue::from(true));
    (app_id.to_owned(), props)
}

impl AppsHandler for FakeApps {
    fn launch(
        &self,
        caller: Option<String>,
        desktop_id: String,
        activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        if desktop_id.is_empty() {
            return Err(fdo::Error::InvalidArgs("empty desktop id".into()));
        }
        self.launched.lock().unwrap().push((
            caller,
            desktop_id,
            activation_token,
            apps::option_str(&options, "action"),
            apps::option_strs(&options, "uris"),
            apps::option_bool(&options, "new_window"),
        ));
        Ok(4242)
    }
    fn launch_command(
        &self,
        _caller: Option<String>,
        command: String,
        _activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        self.commands
            .lock()
            .unwrap()
            .push((command, apps::option_strs(&options, "environment")));
        Ok(7)
    }
    fn running_apps(&self) -> fdo::Result<Vec<AppEntry>> {
        Ok(vec![entry("org.example.Editor", 1 << 20)])
    }
    fn force_stop(&self, app_id: String) -> fdo::Result<()> {
        self.stopped.lock().unwrap().push(app_id);
        Ok(())
    }
    fn memory_candidates(&self) -> fdo::Result<Vec<AppEntry>> {
        Ok(vec![entry("org.example.Browser", 3 << 30)])
    }
    fn background_enabled(&self) -> bool {
        true
    }
}

#[derive(Clone, Default)]
struct FakeState {
    registered: Log<(Option<String>, String)>,
    states: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    acks: Arc<Mutex<Vec<(String, u32)>>>,
}

impl AppStateHandler for FakeState {
    fn register(
        &self,
        caller: Option<String>,
        app_id: String,
        instance: String,
    ) -> fdo::Result<String> {
        self.registered.lock().unwrap().push((caller, app_id));
        Ok(if instance.is_empty() {
            "token-1".into()
        } else {
            instance
        })
    }
    fn push_state(
        &self,
        _: Option<String>,
        instance: String,
        state: Vec<u8>,
        _: bool,
    ) -> fdo::Result<()> {
        self.states.lock().unwrap().insert(instance, state);
        Ok(())
    }
    fn restore(&self, _: Option<String>, instance: String) -> fdo::Result<Vec<u8>> {
        Ok(self
            .states
            .lock()
            .unwrap()
            .get(&instance)
            .cloned()
            .unwrap_or_default())
    }
    fn disable_sudden_termination(&self, _: Option<String>, _: String) -> fdo::Result<()> {
        Ok(())
    }
    fn enable_sudden_termination(&self, _: Option<String>, _: String) -> fdo::Result<()> {
        Ok(())
    }
    fn begin_activity(&self, _: Option<String>, _: String, _: String) -> fdo::Result<u32> {
        Ok(3)
    }
    fn end_activity(&self, _: Option<String>, _: String, activity: u32) -> fdo::Result<()> {
        if activity == 3 {
            Ok(())
        } else {
            Err(fdo::Error::InvalidArgs("unknown activity".into()))
        }
    }
    fn acknowledge_freezing(
        &self,
        _: Option<String>,
        instance: String,
        serial: u32,
    ) -> fdo::Result<()> {
        self.acks.lock().unwrap().push((instance, serial));
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Dialog {
    opened: Log<(Vec<String>, u32)>,
}

impl MemoryDialogHandler for Dialog {
    fn open(&self, candidates: Vec<AppEntry>, serial: u32) -> fdo::Result<()> {
        self.opened
            .lock()
            .unwrap()
            .push((candidates.into_iter().map(|(id, _)| id).collect(), serial));
        Ok(())
    }
    fn close(&self) -> fdo::Result<()> {
        Ok(())
    }
}

#[test]
fn apps_round_trip() {
    let Some(bus) = Bus::start("apps") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };
    let fake = FakeApps::default();
    let hyperde: Connection = bus
        .connect()
        .serve_at(APPS_PATH, AppsServer::new(fake.clone()))
        .unwrap()
        .name(SESSION_MANAGER_BUS_NAME)
        .unwrap()
        .build()
        .unwrap();

    let dock: Connection = bus.connect().build().unwrap();
    let proxy = AppsProxyBlocking::new(&dock).unwrap();
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("action", Value::from("new-private-window"));
    options.insert("uris", Value::from(vec!["file:///a b.txt"]));
    options.insert("new_window", Value::from(true));
    assert_eq!(
        proxy
            .launch("org.example.Browser.desktop", "tok", options)
            .unwrap(),
        4242
    );
    let dock_name = dock.unique_name().unwrap().to_string();
    assert_eq!(
        fake.launched.lock().unwrap()[0],
        (
            Some(dock_name),
            "org.example.Browser.desktop".to_owned(),
            "tok".to_owned(),
            Some("new-private-window".to_owned()),
            vec!["file:///a b.txt".to_owned()],
            true,
        )
    );
    assert!(proxy.launch("", "", HashMap::new()).is_err());

    let mut env: HashMap<&str, Value<'_>> = HashMap::new();
    env.insert("environment", Value::from(vec!["A=1"]));
    assert_eq!(proxy.launch_command("foot", "", env).unwrap(), 7);
    assert_eq!(
        fake.commands.lock().unwrap()[0],
        ("foot".to_owned(), vec!["A=1".to_owned()])
    );

    let running = proxy.get_running_apps().unwrap();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].0, "org.example.Editor");
    assert_eq!(u64::try_from(&*running[0].1["memory"]).unwrap(), 1 << 20);
    assert_eq!(
        proxy.get_memory_candidates().unwrap()[0].0,
        "org.example.Browser"
    );
    proxy.force_stop("org.example.Editor").unwrap();
    assert_eq!(
        fake.stopped.lock().unwrap().clone(),
        vec!["org.example.Editor".to_owned()]
    );
    assert!(proxy.background_enabled().unwrap());

    // AppsChanged and the property change reach the settings.
    let mut changed = proxy.receive_apps_changed().unwrap();
    let (tx, rx) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let _ = tx.send(changed.next().is_some());
    });
    apps::emit_apps_changed(&hyperde).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(true));
    waiter.join().unwrap();

    let mut enabled = proxy.receive_background_enabled_changed();
    let (tx, rx) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let value = enabled.find_map(|c| c.get().ok().filter(|on| !on));
        let _ = tx.send(value);
    });
    apps::emit_background_enabled_changed(&hyperde, false).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(Some(false)));
    waiter.join().unwrap();
}

#[test]
fn app_state_round_trip() {
    let Some(bus) = Bus::start("state") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };
    let fake = FakeState::default();
    let hyperde: Connection = bus
        .connect()
        .serve_at(APP_STATE_PATH, AppStateServer::new(fake.clone()))
        .unwrap()
        .name(SESSION_MANAGER_BUS_NAME)
        .unwrap()
        .build()
        .unwrap();

    let app: Connection = bus.connect().build().unwrap();
    let proxy = AppStateProxyBlocking::new(&app).unwrap();
    let token = proxy.register("org.example.Notes", "").unwrap();
    assert_eq!(token, "token-1");
    assert_eq!(
        fake.registered.lock().unwrap()[0],
        (
            Some(app.unique_name().unwrap().to_string()),
            "org.example.Notes".to_owned()
        )
    );
    proxy.push_state(&token, b"scroll=42", false).unwrap();
    assert_eq!(proxy.restore(&token).unwrap(), b"scroll=42".to_vec());
    assert!(proxy.restore("other").unwrap().is_empty());
    proxy.disable_sudden_termination(&token).unwrap();
    proxy.enable_sudden_termination(&token).unwrap();
    let activity = proxy.begin_activity(&token, "export").unwrap();
    proxy.end_activity(&token, activity).unwrap();
    assert!(proxy.end_activity(&token, 99).is_err());

    // Freezing reaches the app, which acknowledges with the serial.
    let mut freezing = proxy.receive_freezing().unwrap();
    let (tx, rx) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let signal = freezing.next().unwrap();
        let args = signal.args().unwrap();
        let _ = tx.send((args.instance().to_string(), *args.serial()));
    });
    app_state::emit_freezing(&hyperde, &token, 9).unwrap();
    let (instance, serial) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    waiter.join().unwrap();
    assert_eq!((instance.as_str(), serial), ("token-1", 9));
    proxy.acknowledge_freezing(&instance, serial).unwrap();
    assert_eq!(
        fake.acks.lock().unwrap().clone(),
        vec![("token-1".to_owned(), 9)]
    );

    let mut thawed = proxy.receive_thawed().unwrap();
    let mut requested = proxy.receive_state_requested().unwrap();
    let (tx, rx) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let a = requested
            .next()
            .unwrap()
            .args()
            .unwrap()
            .instance()
            .to_string();
        let b = thawed
            .next()
            .unwrap()
            .args()
            .unwrap()
            .instance()
            .to_string();
        let _ = tx.send((a, b));
    });
    app_state::emit_state_requested(&hyperde, "token-1").unwrap();
    app_state::emit_thawed(&hyperde, "token-1").unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10)).unwrap(),
        ("token-1".to_owned(), "token-1".to_owned())
    );
    waiter.join().unwrap();

    // The handler has no thaw: NotSupported.
    match proxy.thaw("org.example.Notes", 0) {
        Err(hyperde_dbus::zbus::Error::MethodError(name, _, _)) => {
            assert_eq!(name.as_str(), "org.freedesktop.DBus.Error.NotSupported")
        }
        other => panic!("expected NotSupported, got {other:?}"),
    }
}

#[test]
fn memory_dialog_round_trip() {
    let Some(bus) = Bus::start("dialog") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };
    let dialog = Dialog::default();
    let shell: Connection = bus
        .connect()
        .serve_at(MEMORY_DIALOG_PATH, MemoryDialogServer::new(dialog.clone()))
        .unwrap()
        .name(SHELL_BUS_NAME)
        .unwrap()
        .build()
        .unwrap();
    let hyperde: Connection = bus.connect().build().unwrap();
    let proxy = MemoryDialogProxyBlocking::new(&hyperde).unwrap();
    let mut chosen = proxy.receive_chosen().unwrap();
    let mut closed = proxy.receive_closed().unwrap();
    proxy
        .open(
            &[
                entry("org.example.Browser", 3 << 30),
                entry("org.example.Mail", 1 << 30),
            ],
            5,
        )
        .unwrap();
    assert_eq!(
        dialog.opened.lock().unwrap().clone(),
        vec![(
            vec![
                "org.example.Browser".to_owned(),
                "org.example.Mail".to_owned()
            ],
            5
        )]
    );

    let (tx, rx) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let c = chosen.next().unwrap();
        let args = c.args().unwrap();
        let first = (*args.serial(), args.app_id().to_string());
        let d = closed.next().unwrap();
        let _ = tx.send((first, *d.args().unwrap().serial()));
    });
    memory_dialog::emit(
        &shell,
        &MemoryDialogSignal::Chosen(5, "org.example.Mail".into()),
    )
    .unwrap();
    memory_dialog::emit(&shell, &MemoryDialogSignal::Closed(5)).unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10)).unwrap(),
        ((5, "org.example.Mail".to_owned()), 5)
    );
    waiter.join().unwrap();
    proxy.close().unwrap();
}
