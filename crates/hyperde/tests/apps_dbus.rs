// The background apps' D-Bus side over a private message bus (unit
// hyperde-apps): a dbus-daemon this test starts itself (configuration and
// socket under the test target's temporary directory) and stops by its PID.
// The user's session bus is never contacted. HyperDE serves org.hyperde.Apps
// and org.hyperde.AppState from the model on a fake kernel tree; a fake shell
// serves the memory dialog. Expected behaviour comes from docs/BACKGROUND.md
// sections 3.6, 3.10 and 4: LaunchCommand starts a process in its own leaf,
// a registration's caller is resolved to its process, Freezing reaches the
// app and its acknowledgement freezes it, a method call to a frozen app's
// name thaws it (the bus monitor), the dialog opens under pressure and its
// answer closes the chosen app, AppsChanged reaches the settings.

mod apps_support;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use apps_support::{Fixture, gone, wait_for};
use hyperde::apps::dbus::{self as apps_dbus, BusAddress};
use hyperde::apps::settings::AppSettings;
use hyperde_dbus::app_state::AppStateProxyBlocking;
use hyperde_dbus::apps::{AppEntry, AppsProxyBlocking};
use hyperde_dbus::memory_dialog::{
    self, MemoryDialogHandler, MemoryDialogServer, MemoryDialogSignal,
};
use hyperde_dbus::zbus::blocking::{Connection, connection};
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::zvariant::Value;
use hyperde_dbus::{MEMORY_DIALOG_PATH, SESSION_MANAGER_BUS_NAME, SHELL_BUS_NAME};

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
            .join(format!("hyperde-apps-bus-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let config = dir.join("bus.conf");
        fs::write(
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
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The dialogs a fake shell was asked to open: candidates and serial.
type Opened = Arc<Mutex<Vec<(Vec<String>, u32)>>>;

#[derive(Clone, Default)]
struct Shell {
    opened: Opened,
}

impl MemoryDialogHandler for Shell {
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

/// HyperDE's connection with the model attached (the fixture's fake bus
/// replaced by the real D-Bus side).
fn serve(fixture: &Fixture, bus: &Bus) -> (Connection, apps_dbus::DbusSide) {
    let connection = apps_dbus::serve_at(bus.connect(), &fixture.apps)
        .unwrap()
        .name(SESSION_MANAGER_BUS_NAME)
        .unwrap()
        .build()
        .unwrap();
    let side = apps_dbus::attach(
        &fixture.apps,
        &connection,
        BusAddress::Address(bus.address.clone()),
    )
    .unwrap();
    (connection, side)
}

#[test]
fn apps_over_the_bus() {
    let Some(bus) = Bus::start("apps") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };
    let fixture = Fixture::new("dbus-apps", AppSettings::default());
    let (_hyperde, _side) = serve(&fixture, &bus);

    let settings: Connection = bus.connect().build().unwrap();
    let proxy = AppsProxyBlocking::new(&settings).unwrap();
    let mut changes = proxy.receive_apps_changed().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(changes.next().is_some());
    });

    // HyperWM's `exec` path.
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("app_id", Value::from("org.example.Sleeper"));
    let pid = proxy.launch_command("exec sleep 30", "", options).unwrap();
    assert!(pid > 0);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10)),
        Ok(true),
        "AppsChanged"
    );
    let leaf = fixture.apps.cgroup_of(pid).unwrap();
    assert!(wait_for(
        || fs::read_to_string(leaf.join("cgroup.procs")).is_ok_and(|t| t.trim() == pid.to_string())
    ));
    let running = proxy.get_running_apps().unwrap();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].0, "org.example.Sleeper");
    assert!(!proxy.background_enabled().unwrap());
    fixture.apps.set_background_enabled(true);
    assert!(wait_for(|| proxy.background_enabled().unwrap_or(false)));

    // Launch of a missing entry answers an error; force stop ends it.
    assert!(
        proxy
            .launch("org.example.Missing", "", HashMap::new())
            .is_err()
    );
    proxy.force_stop("org.example.Sleeper").unwrap();
    assert!(wait_for(|| {
        fixture.apps.end_progress();
        gone(pid)
    }));
    assert!(proxy.force_stop("org.example.Nothing").is_err());
}

#[test]
fn freezing_and_the_bus_monitor() {
    let Some(bus) = Bus::start("freeze") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };
    let settings = AppSettings {
        freeze: true,
        freeze_delay: Duration::from_secs(1),
        ..AppSettings::default()
    };
    let fixture = Fixture::new("dbus-freeze", settings);
    let (_hyperde, _side) = serve(&fixture, &bus);

    // The app: a process of its own (this test binary as the registrant),
    // adopted when its window maps, so that the registration's caller is
    // the app's main process and window process (a registration from a
    // process that only runs inside another app's cgroup links to nothing).
    let mut app = Registrant::start(&bus, "org.example.Notes");
    let pid = app.pid();
    fixture
        .tree
        .add_process(pid, 1, "/usr/bin/notes", "/user/session");
    fixture
        .compositor
        .add_client(0x601, pid, "org.example.Notes");
    fixture.apps.window_opened(0x601, "org.example.Notes");
    let leaf = fixture.apps.cgroup_of(pid).unwrap();
    let instance = app.instance.clone();
    assert!(
        wait_for(|| fixture.entries()["org.example.Notes"]["hypertk"]
            .downcast_ref::<bool>()
            .unwrap_or(false)),
        "the caller's process links the registration to its app"
    );
    app.send("push page=3");
    assert_eq!(app.expect("ok"), "");
    app.send("restore");
    assert_eq!(app.expect("restored "), "page=3");

    fixture
        .apps
        .background_window(0x601, true, pid, true, "org.example.Notes");
    fixture.apps.tick(Instant::now() + Duration::from_secs(2));
    let serial = app.expect(&format!("freezing {instance} "));
    app.send(&format!("ack {serial}"));
    assert_eq!(app.expect("ok"), "");
    assert_eq!(fs::read_to_string(leaf.join("cgroup.freeze")).unwrap(), "1");

    // Another program calls the frozen app: the monitor thaws it.
    // The app answers nothing (no object server): short timeouts keep the
    // calls coming until the monitor, started asynchronously, sees one.
    let other: Connection = bus
        .connect()
        .method_timeout(Duration::from_millis(200))
        .build()
        .unwrap();
    let app_name = app.name.clone();
    let caller = std::thread::spawn(move || {
        // Any call will do; the app answers nothing for this path.
        for _ in 0..30 {
            let _ = other.call_method(
                Some(app_name.as_str()),
                "/org/example/Nothing",
                Some("org.freedesktop.DBus.Peer"),
                "Ping",
                &(),
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    assert!(wait_for(
        || fs::read_to_string(leaf.join("cgroup.freeze")).is_ok_and(|t| t == "0")
    ));
    assert_eq!(app.expect(&format!("thawed {instance}")), "");
    caller.join().unwrap();

    // The shell's Thaw over the bus.
    fixture.apps.tick(Instant::now() + Duration::from_secs(5));
    let serial = app.expect(&format!("freezing {instance} "));
    app.send(&format!("ack {serial}"));
    assert_eq!(app.expect("ok"), "");
    assert_eq!(fs::read_to_string(leaf.join("cgroup.freeze")).unwrap(), "1");
    let shell: Connection = bus.connect().build().unwrap();
    AppStateProxyBlocking::new(&shell)
        .unwrap()
        .thaw("org.example.Notes", 0)
        .unwrap();
    assert_eq!(fs::read_to_string(leaf.join("cgroup.freeze")).unwrap(), "0");

    // The registration ends when the app leaves the bus.
    app.send("quit");
    assert!(wait_for(|| {
        !fixture.entries()["org.example.Notes"]["hypertk"]
            .downcast_ref::<bool>()
            .unwrap_or(true)
    }));
    fixture.apps.force_stop("org.example.Notes").unwrap();
    assert!(wait_for(|| {
        fixture.apps.end_progress();
        gone(pid)
    }));
}

/// The environment that makes [`registrant_role`] act, with the bus's address.
const REGISTRANT_BUS: &str = "HYPERDE_TEST_REGISTRANT_BUS";
/// The app id the registrant registers.
const REGISTRANT_APP: &str = "HYPERDE_TEST_REGISTRANT_APP";

/// A HyperTK app's side of org.hyperde.AppState in a process of its own: this
/// test binary run again with [`REGISTRANT_BUS`] set. It registers and then
/// answers lines on its standard input (`push <text>`, `restore`,
/// `ack <serial>`, `quit`) and reports on its standard output, in lines that
/// start with `@@` (libtest prints its own lines there too): its unique name,
/// its instance, the `Freezing` and `Thawed` signals and its answers.
struct Registrant {
    child: Child,
    input: std::process::ChildStdin,
    lines: mpsc::Receiver<String>,
    pending: std::collections::VecDeque<String>,
    name: String,
    instance: String,
}

impl Registrant {
    fn start(bus: &Bus, app_id: &str) -> Registrant {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "registrant_role",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(REGISTRANT_BUS, &bus.address)
            .env(REGISTRANT_APP, app_id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                // libtest's "test registrant_role ... " has no line end of
                // its own: the first report follows it on its line.
                if let Some((_, said)) = line.split_once("@@")
                    && tx.send(said.to_owned()).is_err()
                {
                    break;
                }
            }
        });
        let mut registrant = Registrant {
            child,
            input,
            lines,
            pending: std::collections::VecDeque::new(),
            name: String::new(),
            instance: String::new(),
        };
        registrant.name = registrant.expect("name ");
        registrant.instance = registrant.expect("instance ");
        registrant
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn send(&mut self, line: &str) {
        use std::io::Write;
        writeln!(self.input, "{line}").unwrap();
        self.input.flush().unwrap();
    }

    /// The rest of the next line that starts with `prefix` (lines that do
    /// not are kept for later calls); waits up to 10 s.
    fn expect(&mut self, prefix: &str) -> String {
        let take = |line: &str| {
            line.strip_prefix(prefix)
                .map(str::to_owned)
                .or((line == prefix.trim_end()).then(String::new))
        };
        if let Some(index) = self.pending.iter().position(|l| take(l).is_some()) {
            let line = self.pending.remove(index).unwrap();
            return take(&line).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self.lines.recv_timeout(left).unwrap_or_else(|_| {
                panic!(
                    "the registrant did not say `{prefix}` (pending: {:?})",
                    self.pending
                )
            });
            if let Some(rest) = take(&line) {
                return rest;
            }
            self.pending.push_back(line);
        }
    }
}

impl Drop for Registrant {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The registrant's side (see [`Registrant`]); nothing in an ordinary run.
#[test]
fn registrant_role() {
    use std::io::Write;
    let Ok(address) = std::env::var(REGISTRANT_BUS) else {
        return;
    };
    let app_id = std::env::var(REGISTRANT_APP).unwrap();
    let say = |line: String| {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "@@{line}");
        let _ = out.flush();
    };
    let app: Connection = connection::Builder::address(address.as_str())
        .unwrap()
        .build()
        .unwrap();
    let state = AppStateProxyBlocking::new(&app).unwrap();
    let instance = state.register(&app_id, "").unwrap();
    let freezing = state.receive_freezing().unwrap();
    let thawed = state.receive_thawed().unwrap();
    std::thread::spawn(move || {
        for signal in freezing {
            if let Ok(args) = signal.args() {
                say(format!("freezing {} {}", args.instance(), args.serial()));
            }
        }
    });
    std::thread::spawn(move || {
        for signal in thawed {
            if let Ok(args) = signal.args() {
                say(format!("thawed {}", args.instance()));
            }
        }
    });
    say(format!("name {}", app.unique_name().unwrap()));
    say(format!("instance {instance}"));
    let answer = |result: Result<(), String>| match result {
        Ok(()) => say("ok".into()),
        Err(e) => say(format!("error {e}")),
    };
    for line in std::io::stdin().lines() {
        let Ok(line) = line else { break };
        let (command, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        match command {
            "push" => answer(
                state
                    .push_state(&instance, rest.as_bytes(), false)
                    .map_err(|e| e.to_string()),
            ),
            "restore" => match state.restore(&instance) {
                Ok(data) => say(format!("restored {}", String::from_utf8_lossy(&data))),
                Err(e) => say(format!("error {e}")),
            },
            "ack" => answer(
                rest.parse::<u32>()
                    .map_err(|e| e.to_string())
                    .and_then(|serial| {
                        state
                            .acknowledge_freezing(&instance, serial)
                            .map_err(|e| e.to_string())
                    }),
            ),
            "quit" => break,
            _ => say(format!("error unknown command {command}")),
        }
    }
}

#[test]
fn memory_dialog_over_the_bus() {
    let Some(bus) = Bus::start("dialog") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };
    let fixture = Fixture::with_config("dbus-dialog", AppSettings::default(), |c| {
        c.stop_grace = Duration::from_millis(100)
    });
    let shell_handler = Shell::default();
    let shell: Connection = bus
        .connect()
        .serve_at(
            MEMORY_DIALOG_PATH,
            MemoryDialogServer::new(shell_handler.clone()),
        )
        .unwrap()
        .name(SHELL_BUS_NAME)
        .unwrap()
        .build()
        .unwrap();
    let (_hyperde, _side) = serve(&fixture, &bus);

    fixture.tree.desktop_entry(
        "org.example.Big.desktop",
        "[Desktop Entry]\nType=Application\nName=Big\nExec=sleep 30\n",
    );
    let pid = fixture
        .apps
        .launch("org.example.Big", "", &HashMap::new())
        .unwrap();
    fixture.compositor.add_client(0x701, pid, "org.example.Big");
    fixture.apps.window_opened(0x701, "org.example.Big");
    fixture
        .apps
        .background_window(0x701, true, pid, true, "org.example.Big");

    let t0 = Instant::now();
    fixture.apps.tick(t0);
    fixture.tree.set_pressure(400_000, 200_000);
    fixture.apps.tick(t0 + Duration::from_secs(2));
    assert!(
        wait_for(|| !shell_handler.opened.lock().unwrap().is_empty()),
        "Open reached the shell"
    );
    let (candidates, serial) = shell_handler.opened.lock().unwrap()[0].clone();
    assert_eq!(candidates, vec!["org.example.Big"]);

    memory_dialog::emit(
        &shell,
        &MemoryDialogSignal::Chosen(serial, "org.example.Big".into()),
    )
    .unwrap();
    assert!(
        wait_for(|| fixture.compositor.calls().contains(&"close 701".to_owned())),
        "the chosen app's windows get close requests"
    );
    memory_dialog::emit(&shell, &MemoryDialogSignal::Closed(serial)).unwrap();
    // SIGTERM after the grace period.
    std::thread::sleep(Duration::from_millis(150));
    fixture.apps.tick(Instant::now());
    assert!(wait_for(|| {
        fixture.apps.end_progress();
        gone(pid)
    }));
}
