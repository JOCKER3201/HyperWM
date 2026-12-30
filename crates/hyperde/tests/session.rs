// The session manager's process tests (unit hyperde-session). They run the
// `hyperde` binary against fakes that this test binary plays itself (hence
// `harness = false` and its own main): HyperWM's crash watchdog and HyperWM
// (a lock file, a request socket that runs `dispatch exec` with the
// environment it gives its children, an event socket, a Wayland socket),
// services as `sh -c` scripts, the shell's end-session dialog and screen
// shield and logind's manager on private message buses (dbus-daemons this
// test starts with configurations under CARGO_TARGET_TMPDIR and stops by
// their PIDs). Nothing of the running session is used: every directory
// (runtime, state, configuration, packaged defaults, cgroups, procfs, sysfs)
// is private, and the environment of every process starts empty. The
// settings are a hyperde.lua the test writes (`--config`).
//
// The checks carry over HyperDE's script tests (tests/test_hyperde.py, this
// project's code; acceptance criteria where the behaviour stays) under their
// names; the rest test the parts designed anew. Expected values come from
// the script's tests, hyperde-dbus's documentation and docs/BACKGROUND.md
// section 3.3.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyperde_dbus::end_session_dialog::{
    self, DialogSignal, EndSessionDialogHandler, EndSessionDialogServer,
};
use hyperde_dbus::memory::{MemoryHandler, MemoryServer};
use hyperde_dbus::screen_shield::{ScreenShieldHandler, ScreenShieldServer};
use hyperde_dbus::session_manager::SessionManagerProxyBlocking;
use hyperde_dbus::zbus::blocking::{Connection, connection};
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::zvariant::{OwnedObjectPath, OwnedValue};
use hyperde_dbus::{
    END_SESSION_DIALOG_PATH, EndSessionAction, MEMORY_BUS_NAME, MEMORY_PATH, SCREEN_SHIELD_PATH,
    SHELL_BUS_NAME, zbus,
};

const HYPERDE: &str = env!("CARGO_BIN_EXE_hyperde");

// --------------------------------------------------------------- fakes ---

/// Plays HyperWM's crash watchdog: runs the fake HyperWM, starts it again
/// after a crash (non-zero exit) as the next instance, ends when it ends
/// cleanly.
fn fake_watchdog() -> ! {
    let exe = std::env::current_exe().unwrap();
    let mut generation = 1;
    loop {
        let status = Command::new(&exe)
            .arg("fake-hyperwm")
            .arg(generation.to_string())
            .status()
            .unwrap();
        if status.success() {
            std::process::exit(0);
        }
        generation += 1;
    }
}

/// Plays HyperWM: instance `hyperwm_<generation>_test` with its Wayland
/// socket, request socket, event socket and lock file. The request socket
/// runs `dispatch exec` through the shell with the environment HyperWM gives
/// its children (a display, a large value), unless `FAKE_REPORT=0`; every
/// request goes to `$XDG_RUNTIME_DIR/hyperwm-requests`. A file `quit` in
/// the instance directory ends it cleanly, `crash` with status 1.
fn fake_hyperwm(generation: u32) -> ! {
    let runtime = PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap());
    let signature = format!("hyperwm_{generation}_test");
    let dir = runtime.join("hyperwm").join(&signature);
    std::fs::create_dir_all(&dir).unwrap();
    let wayland = runtime.join(format!("wayland-{generation}"));
    let _ = std::fs::remove_file(&wayland);
    let _wayland_listener = UnixListener::bind(&wayland).unwrap();
    let events = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in events.incoming().flatten() {
            held.push(stream);
        }
    });
    let requests = UnixListener::bind(dir.join(".socket.sock")).unwrap();
    let mut children: HashMap<String, String> = std::env::vars().collect();
    children.insert("HYPERWM_INSTANCE_SIGNATURE".into(), signature.clone());
    children.insert("WAYLAND_DISPLAY".into(), format!("wayland-{generation}"));
    children.insert("DISPLAY".into(), format!(":{generation}"));
    children.insert("BIG".into(), "x".repeat(20000));
    let log = runtime.join("hyperwm-requests");
    std::thread::spawn(move || {
        for mut stream in requests.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buffer = vec![0u8; 65536];
            let n = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log)
                .unwrap();
            writeln!(file, "{signature} {request}").unwrap();
            let reply = if let Some(command) = request.strip_prefix("dispatch exec ") {
                if std::env::var("FAKE_REPORT").as_deref() == Ok("0") {
                    "error: the stand-in runs nothing".to_owned()
                } else {
                    let mut sh = Command::new("/bin/sh");
                    sh.arg("-c")
                        .arg(command)
                        .env_clear()
                        .envs(&children)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    // SAFETY: setsid in the child before exec.
                    unsafe {
                        sh.pre_exec(|| {
                            rustix::process::setsid()
                                .map(|_| ())
                                .map_err(std::io::Error::from)
                        });
                    }
                    let _ = sh.spawn();
                    "ok".to_owned()
                }
            } else {
                match request.as_str() {
                    "background on" | "background off" => "ok".into(),
                    "background" => "off".into(),
                    "j/clients" => "[]".into(),
                    "j/monitors" => r#"[{"name": "DP-1"}, {"name": "eDP-1"}]"#.into(),
                    _ => "error: the stand-in does not know this request".into(),
                }
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    std::fs::write(
        dir.join("hyperwm.lock"),
        format!("{}\nwayland-{generation}\n", std::process::id()),
    )
    .unwrap();
    loop {
        if dir.join("quit").exists() {
            let _ = std::fs::remove_file(&wayland);
            let _ = std::fs::remove_file(dir.join("hyperwm.lock"));
            std::process::exit(0);
        }
        if dir.join("crash").exists() {
            let _ = std::fs::remove_file(&wayland);
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

// ------------------------------------------------------------- harness ---

fn wait_for<T>(what: &str, timeout: Duration, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait(what: &str, check: impl FnMut() -> bool) {
    let mut check = check;
    wait_for(what, Duration::from_secs(20), || check().then_some(()));
}

/// A private dbus-daemon, stopped (by its PID) on drop.
struct Bus {
    child: Child,
    address: String,
}

impl Bus {
    fn start(dir: &Path, name: &str, services: Option<&Path>) -> Bus {
        let config = dir.join(format!("{name}.conf"));
        let servicedir = services
            .map(|d| format!("  <servicedir>{}</servicedir>\n", d.display()))
            .unwrap_or_default();
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
{servicedir}  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                dir.join(name).display()
            ),
        )
        .unwrap();
        let mut child = Command::new("/usr/bin/dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .arg("--print-address=1")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        Bus {
            child,
            address: line.trim().to_owned(),
        }
    }

    fn connect(&self) -> Connection {
        connection::Builder::address(self.address.as_str())
            .unwrap()
            .build()
            .unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One session under test.
struct Session {
    dir: PathBuf,
    runtime: PathBuf,
    out: PathBuf,
    child: Child,
    socket: PathBuf,
    bus: Bus,
    system: Option<Bus>,
    a11y: Option<(Connection, Arc<Mutex<bool>>)>,
    /// The fake `org.hyperde.Memory1` helper's connection to the system bus.
    _memory: Option<Connection>,
}

/// A string as a Lua literal.
fn lua_str(text: &str) -> String {
    let mut quoted = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// A list of strings as a Lua table.
fn lua_list(items: &[&str]) -> String {
    let quoted: Vec<String> = items.iter().map(|i| lua_str(i)).collect();
    format!("{{ {} }}", quoted.join(", "))
}

/// The accessibility bus's status object (`org.a11y.Status` at
/// `/org/a11y/bus`), as a test plays it.
struct A11yStatus(Arc<Mutex<bool>>);

#[zbus::interface(name = "org.a11y.Status")]
impl A11yStatus {
    #[zbus(property)]
    fn is_enabled(&self) -> bool {
        *self.0.lock().unwrap()
    }
    #[zbus(property)]
    fn set_is_enabled(&mut self, enabled: bool) {
        *self.0.lock().unwrap() = enabled;
    }
}

#[derive(Default)]
struct Options {
    /// Services as (name, `sh -c` script, more fields of the entry such as
    /// `restart_delay = 0.2`).
    services: Vec<(&'static str, String, Vec<&'static str>)>,
    /// Fields of the `hyperde.config{}` table (`env_timeout = 60`); a key
    /// replaces the harness's own field of the same key.
    extra: Vec<String>,
    /// More statements of hyperde.lua.
    lua: Vec<String>,
    report: bool,
    standalone: bool,
    logind: bool,
    services_dir: bool,
    own_bus: bool,
    a11y: bool,
    /// A fake `org.hyperde.Memory1` on the system bus (needs `logind`),
    /// served before the session starts.
    memory: Option<FakeMemory>,
    /// Leaves out the configured `cgroup-root`, so that the session asks the
    /// helper for a delegated cgroup.
    delegated_root: bool,
    setup: Option<Setup>,
}

/// Prepares a test's directory before the session starts.
type Setup = Box<dyn Fn(&Path)>;

/// A fresh directory for one session. The stand-ins' sockets live below it
/// (`r/hyperwm/hyperwm_1_test/.socket2.sock`), and a socket's path must fit a
/// sockaddr_un (107 bytes): the directory has the shortest free name `h<k>`
/// right below the target directory (found by its CACHEDIR.TAG), so that a
/// target directory with a long name still leaves room. A name is taken by
/// creating the directory; one left by a test process that ended is stale
/// and taken over. The owner's process id and the tag are written into it.
fn test_root(tag: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let target = exe
        .ancestors()
        .find(|dir| dir.join("CACHEDIR.TAG").is_file())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
    let me = std::process::id();
    for k in 0.. {
        let dir = target.join(format!("h{k}"));
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                std::fs::write(dir.join("owner"), me.to_string()).unwrap();
                std::fs::write(dir.join("tag"), tag).unwrap();
                return dir;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let owner: Option<u32> = std::fs::read_to_string(dir.join("owner"))
                    .ok()
                    .and_then(|t| t.trim().parse().ok());
                // Without an owner yet, another process may just have made
                // it; only an old one is stale.
                let old = || {
                    std::fs::metadata(&dir)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(60))
                };
                let stale = match owner {
                    Some(pid) => pid != me && !Path::new(&format!("/proc/{pid}")).exists(),
                    None => old(),
                };
                if stale {
                    let _ = std::fs::remove_dir_all(&dir);
                    if std::fs::create_dir(&dir).is_ok() {
                        std::fs::write(dir.join("owner"), me.to_string()).unwrap();
                        std::fs::write(dir.join("tag"), tag).unwrap();
                        return dir;
                    }
                }
            }
            Err(e) => panic!("cannot make {}: {e}", dir.display()),
        }
    }
    unreachable!("the names are endless")
}

impl Session {
    fn start(tag: &str, options: Options) -> Session {
        let dir = test_root(tag);
        let runtime = dir.join("r");
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::set_permissions(
            &runtime,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        for d in [
            "cg/hyperde",
            "proc",
            "sys",
            "state",
            "config",
            "xdg",
            "share",
            "defaults",
        ] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let services_dir = dir.join("services");
        if options.services_dir {
            std::fs::create_dir_all(&services_dir).unwrap();
            let portal = format!(
                "[D-BUS Service]\nName=org.freedesktop.portal.Desktop\nExec=/bin/sh -c \"env > {}/portal-env\"\n",
                out.display()
            );
            std::fs::write(
                services_dir.join("org.freedesktop.portal.Desktop.service"),
                portal,
            )
            .unwrap();
        }
        if let Some(setup) = &options.setup {
            setup(&dir);
        }
        let bus = Bus::start(
            &dir,
            "bus",
            options.services_dir.then_some(services_dir.as_path()),
        );
        let system = options.logind.then(|| Bus::start(&dir, "system", None));
        let memory = options.memory.clone().map(|fake| {
            let connection = system
                .as_ref()
                .expect("the helper needs the system bus")
                .connect();
            connection
                .object_server()
                .at(MEMORY_PATH, MemoryServer::new(fake))
                .unwrap();
            connection.request_name(MEMORY_BUS_NAME).unwrap();
            connection
        });
        let a11y = options.a11y.then(|| {
            let flag = Arc::new(Mutex::new(false));
            let connection = bus.connect();
            connection
                .object_server()
                .at("/org/a11y/bus", A11yStatus(flag.clone()))
                .unwrap();
            connection.request_name("org.a11y.Bus").unwrap();
            (connection, flag)
        });
        let exe = std::env::current_exe().unwrap();
        let exe = exe.to_string_lossy();
        let mut config = vec![
            format!("compositor = {}", lua_list(&[&exe, "fake-watchdog"])),
            format!(
                "standalone_compositor = {}",
                lua_list(&[&exe, "fake-watchdog"])
            ),
            "stop_timeout = 2".into(),
            "end_grace = 1".into(),
            "portals = false".into(),
            "accessibility = false".into(),
            "autostart = false".into(),
            // No test hands its environment to the user's service manager
            // (a test that checks it sets a command of its own).
            "activation_env_command = { }".into(),
        ];
        if options.own_bus {
            config.push(format!(
                "session_bus = {}",
                lua_list(&[
                    "dbus-daemon",
                    &format!("--config-file={}", dir.join("bus.conf").display())
                ])
            ));
        }
        // A key of `extra` replaces the default line of the same key.
        config.retain(|line| {
            let key = line.split(" = ").next().unwrap_or_default();
            !options
                .extra
                .iter()
                .any(|e| e.split(" = ").next() == Some(key))
        });
        config.extend(options.extra.iter().cloned());
        let mut apps = vec![
            format!(
                "[\"cgroup-mount\"] = {}",
                lua_str(&dir.join("cg").display().to_string())
            ),
            format!(
                "[\"proc-root\"] = {}",
                lua_str(&dir.join("proc").display().to_string())
            ),
            format!(
                "[\"sys-root\"] = {}",
                lua_str(&dir.join("sys").display().to_string())
            ),
        ];
        if !options.delegated_root {
            apps.push("[\"cgroup-root\"] = \"/hyperde\"".into());
        }
        config.push(format!("apps = {{\n    {},\n  }}", apps.join(",\n    ")));
        let mut text = format!("hyperde.config{{\n  {},\n}}\n", config.join(",\n  "));
        for (name, command, settings) in &options.services {
            let mut fields = vec![
                format!("name = {}", lua_str(name)),
                format!("command = {}", lua_list(&["sh", "-c", command])),
            ];
            fields.extend(settings.iter().map(|s| (*s).to_owned()));
            text.push_str(&format!("hyperde.service{{ {} }}\n", fields.join(", ")));
        }
        for statement in &options.lua {
            text.push_str(statement);
            text.push('\n');
        }
        let config_path = dir.join("hyperde.lua");
        std::fs::write(&config_path, text).unwrap();

        let mut command = Command::new(HYPERDE);
        command.arg("--config").arg(&config_path);
        if options.standalone {
            command.arg("--standalone");
        }
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &dir)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_CONFIG_DIRS", dir.join("xdg"))
            .env("XDG_DATA_HOME", dir.join("share"))
            .env("XDG_DATA_DIRS", dir.join("share"))
            .env("HYPERDE_ROOT", dir.join("no-root"))
            .env("HYPERDE_DEFAULTS_DIR", dir.join("defaults"))
            .env("OUT", &out)
            // Only a private PipeWire socket, never the system one.
            .env("PIPEWIRE_REMOTE", dir.join("pipewire-0"))
            .env("FAKE_REPORT", if options.report { "1" } else { "0" })
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                system
                    .as_ref()
                    .map(|s| s.address.clone())
                    .unwrap_or_else(|| {
                        format!("unix:path={}", dir.join("no-system-bus").display())
                    }),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if !options.own_bus {
            command.env("DBUS_SESSION_BUS_ADDRESS", &bus.address);
        }
        let child = command.spawn().unwrap();
        let socket = runtime.join("hyperde").join(format!("{}.sock", child.id()));
        let session = Session {
            dir,
            runtime,
            out,
            child,
            socket,
            bus,
            system,
            a11y,
            _memory: memory,
        };
        wait("the control socket", || session.socket.exists());
        session
    }

    fn ctl(&self, args: &[&str]) -> (i32, String) {
        let output = Command::new(HYPERDE)
            .arg("ctl")
            .arg("--socket")
            .arg(&self.socket)
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        (output.status.code().unwrap_or(-1), text)
    }

    fn states(&self) -> HashMap<String, String> {
        let (code, output) = self.ctl(&[]);
        assert_eq!(code, 0, "{output}");
        output
            .lines()
            .filter_map(|line| {
                let line = line.split(" (pid").next()?;
                let (name, state) = line.split_once(": ")?;
                Some((name.to_owned(), state.to_owned()))
            })
            .collect()
    }

    fn state(&self, name: &str) -> String {
        self.states().get(name).cloned().unwrap_or_default()
    }

    fn pid_of(&self, name: &str) -> i32 {
        let (_, output) = self.ctl(&[name]);
        output
            .split("pid ")
            .nth(1)
            .and_then(|rest| rest.trim_end().trim_end_matches(')').parse().ok())
            .unwrap_or_else(|| panic!("no pid in {output}"))
    }

    fn lines(&self, file: &str) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.out.join(file))
            .unwrap_or_default()
            .lines()
            .map(|l| l.split_whitespace().map(str::to_owned).collect())
            .collect()
    }

    fn count(&self, file: &str) -> usize {
        self.lines(file).len()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("state/hyperde/hyperde.log")).unwrap_or_default()
    }

    fn requests(&self) -> Vec<String> {
        std::fs::read_to_string(self.runtime.join("hyperwm-requests"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn instance_pid(&self, generation: u32) -> i32 {
        let lock = self
            .runtime
            .join(format!("hyperwm/hyperwm_{generation}_test/hyperwm.lock"));
        let text = wait_for("the instance's lock file", Duration::from_secs(20), || {
            std::fs::read_to_string(&lock)
                .ok()
                .filter(|t| t.lines().count() == 2)
        });
        text.lines().next().unwrap().parse().unwrap()
    }

    fn trigger(&self, generation: u32, what: &str) {
        std::fs::write(
            self.runtime
                .join(format!("hyperwm/hyperwm_{generation}_test/{what}")),
            "",
        )
        .unwrap();
    }

    fn wait_exit(&mut self, timeout: Duration) -> i32 {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap_or(-1);
            }
            assert!(Instant::now() < deadline, "the session did not end");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn session_manager(&self, connection: &Connection) -> SessionManagerProxyBlocking<'static> {
        SessionManagerProxyBlocking::new(connection).unwrap()
    }

    fn wait_running(&self, connection: &Connection) {
        let proxy = self.session_manager(connection);
        wait("the session to run", || proxy.running().unwrap_or(false));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = rustix::process::kill_process(
                rustix::process::Pid::from_child(&self.child),
                rustix::process::Signal::TERM,
            );
            let deadline = Instant::now() + Duration::from_secs(20);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = &self.system;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn alive(pid: i32) -> bool {
    hyperde::hyperwm::process_alive(pid)
}

/// What a service writes on start: the variables HyperDE hands over.
const REPORT_LINE: &str = r#"echo "$WAYLAND_DISPLAY $HYPERWM_INSTANCE_SIGNATURE ${DISPLAY:-none} ${#BIG}" >> "$OUT/steady""#;

/// A Wayland client: it ends with an error when its compositor's socket goes
/// away.
const WAYLAND_CLIENT: &str =
    r#"; while [ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]; do sleep 0.05; done; exit 1"#;

// --------------------------------------------------------------- tests ---

// test_hyperde.py SessionTests.test_supervision_and_control. A new instance
// after a crash keeps the services running (docs/PICTURE.md section 4.17);
// the service here is a Wayland client, which ends with its compositor and
// comes back on the new instance with its environment.
fn test_supervision_and_control() {
    let mut s = Session::start(
        "sup",
        Options {
            services: vec![
                (
                    "steady",
                    format!("{REPORT_LINE}{WAYLAND_CLIENT}"),
                    vec!["restart_delay = 0.2"],
                ),
                (
                    "crashy",
                    r#"echo x >> "$OUT/crashy"; exit 3"#.into(),
                    vec!["restart_delay = 0.1", "max_restarts = 2"],
                ),
                ("clean", r#"echo x >> "$OUT/clean"; exit 0"#.into(), vec![]),
            ],
            extra: vec!["env_timeout = 60".into()],
            report: true,
            ..Options::default()
        },
    );
    wait("steady to start", || s.count("steady") == 1);
    // The service got HyperWM's reported environment, the large value included.
    assert_eq!(
        s.lines("steady")[0],
        ["wayland-1", "hyperwm_1_test", ":1", "20000"]
    );
    let quoted = hyperde::session::manager::shell_quote(HYPERDE);
    assert!(
        s.requests()
            .contains(&format!("hyperwm_1_test dispatch exec {quoted} report-env")),
        "{:?}",
        s.requests()
    );

    // A crashing service comes back until it hits its limit; a clean exit stays down.
    wait("crashy to be given up on", || s.state("crashy") == "failed");
    assert_eq!(s.count("crashy"), 3);
    wait("clean to stay stopped", || s.state("clean") == "stopped");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(s.count("clean"), 1);

    // ctl: stop, toggle, restart and start.
    assert_eq!(s.ctl(&["steady", "stop"]).0, 0);
    assert_eq!(s.state("steady"), "stopped");
    assert_eq!(s.ctl(&["steady", "toggle"]).0, 0);
    wait("steady to start again", || s.count("steady") == 2);
    assert_eq!(s.state("steady"), "running");
    assert_eq!(s.ctl(&["steady", "restart"]).0, 0);
    wait("steady to restart", || s.count("steady") == 3);
    assert_eq!(s.ctl(&["clean", "start"]).0, 0);
    wait("clean to run again", || s.count("clean") == 2);
    let (code, output) = s.ctl(&["nothing", "start"]);
    assert_ne!(code, 0);
    assert!(output.contains("no service named"), "{output}");
    let (code, _) = s.ctl(&["steady", "explode"]);
    assert_eq!(code, 2, "argparse refuses an unknown action");

    // HyperWM crashes; the watchdog starts a new instance and the service
    // follows it, with the new instance's environment.
    s.instance_pid(1);
    s.trigger(1, "crash");
    wait("steady on the new instance", || {
        s.lines("steady")
            .last()
            .is_some_and(|l| l == &["wayland-2", "hyperwm_2_test", ":2", "20000"])
    });
    assert!(
        s.log()
            .contains("the compositor started again; the services keep running")
    );

    // HyperWM ends normally: the session ends with its status and the services stop.
    let steady = s.pid_of("steady");
    s.trigger(2, "quit");
    assert_eq!(s.wait_exit(Duration::from_secs(20)), 0);
    assert!(!alive(steady));
    assert!(!s.socket.exists());
}

// SessionTests.test_a_missing_optional_program_is_left_out.
fn test_a_missing_optional_program_is_left_out() {
    let s = Session::start(
        "opt",
        Options {
            services: vec![(
                "steady",
                r#"echo x >> "$OUT/steady"; exec sleep 1000"#.into(),
                vec![],
            )],
            lua: vec![
                r#"hyperde.service{ name = "optional", command = { "hyperde-test-no-such-program" }, optional = true }"#.into(),
                r#"hyperde.service{ name = "needed", command = { "hyperde-test-no-such-program" } }"#.into(),
            ],
            report: true,
            ..Options::default()
        },
    );
    wait("steady to start", || s.count("steady") == 1);
    wait("the missing required program to fail", || {
        s.state("needed") == "failed"
    });
    assert_eq!(s.state("optional"), "unavailable");
    // Asked for again, it is checked again rather than retried in a loop.
    assert_eq!(s.ctl(&["optional", "start"]).0, 0);
    wait("optional to be left out again", || {
        s.state("optional") == "unavailable"
    });
}

// SessionTests.test_services_start_without_a_report_and_restart_when_it_comes.
fn test_services_start_without_a_report_and_restart_when_it_comes() {
    let s = Session::start(
        "late",
        Options {
            services: vec![("steady", format!("{REPORT_LINE}; exec sleep 1000"), vec![])],
            extra: vec!["env_timeout = 0.5".into()],
            report: false,
            ..Options::default()
        },
    );
    wait("steady to start after the wait", || s.count("steady") == 1);
    assert_eq!(
        s.lines("steady")[0],
        ["wayland-1", "hyperwm_1_test", "none", "0"]
    );
    let log = s.log();
    assert!(
        log.contains(
            "did not take the request to report its environment: error: the stand-in runs nothing"
        ),
        "{log}"
    );
    assert!(log.contains("did not report its environment"), "{log}");

    // A late report restarts the service with HyperWM's environment, which
    // replaces the session's own one completely (OUT included).
    let status = Command::new(HYPERDE)
        .arg("report-env")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("OUT", &s.out)
        .env("HYPERDE_SOCKET", &s.socket)
        .env("HYPERWM_INSTANCE_SIGNATURE", "hyperwm_1_test")
        .env("DISPLAY", ":9")
        .status()
        .unwrap();
    assert!(status.success());
    wait("steady to restart with the report", || {
        s.count("steady") == 2
    });
    assert_eq!(
        s.lines("steady")[1][..3],
        ["wayland-1", "hyperwm_1_test", ":9"]
    );
}

// The request reaches HyperWM through the exec dispatcher: HyperWM has no
// Lua `eval`.
fn test_the_request_goes_through_the_exec_dispatcher() {
    let s = Session::start(
        "exec",
        Options {
            services: vec![("steady", format!("{REPORT_LINE}; exec sleep 1000"), vec![])],
            extra: vec!["env_timeout = 60".into()],
            report: true,
            ..Options::default()
        },
    );
    wait("steady to start with the report", || s.count("steady") == 1);
    assert_eq!(
        s.lines("steady")[0],
        ["wayland-1", "hyperwm_1_test", ":1", "20000"]
    );
    let asked: Vec<String> = s
        .requests()
        .into_iter()
        .filter(|r| r.contains("report-env"))
        .map(|r| r.split_whitespace().nth(1).unwrap_or_default().to_owned())
        .collect();
    assert_eq!(asked, ["dispatch"]);
}

fn raw_request(socket: &Path, payload: &[u8]) -> serde_json::Value {
    let mut client = UnixStream::connect(socket).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    client.write_all(payload).unwrap();
    client.write_all(b"\n").unwrap();
    let mut data = Vec::new();
    client.read_to_end(&mut data).unwrap();
    serde_json::from_slice(&data).unwrap()
}

// SessionTests.test_bad_requests_leave_the_session_running.
fn test_bad_requests_leave_the_session_running() {
    let mut s = Session::start(
        "bad",
        Options {
            services: vec![(
                "steady",
                r#"echo up >> "$OUT/steady"; exec sleep 1000"#.into(),
                vec![],
            )],
            report: true,
            ..Options::default()
        },
    );
    wait("steady to start", || s.count("steady") == 1);
    let deep = [vec![b'['; 100_000], vec![b']'; 100_000]].concat();
    let bad: Vec<&[u8]> = vec![
        br#"{"service": ["steady"], "action": "start"}"#,
        &deep,
        br#"{"action": "environment", "instance": "hyperwm_1_test", "env": {"X": "a\u0000b"}}"#,
        br#"{"action": "environment", "instance": "hyperwm_1_test", "env": {"A=B": "c"}}"#,
        b"not json",
        br#"{"action": "tablet", "tablet": "on"}"#,
    ];
    for payload in bad {
        assert_eq!(raw_request(&s.socket, payload)["ok"], false);
    }
    assert!(matches!(s.child.try_wait(), Ok(None)));
    assert_eq!(s.state("steady"), "running");
    // "start" on a running service leaves it alone.
    assert_eq!(s.ctl(&["steady", "start"]).0, 0);
    assert_eq!(s.state("steady"), "running");
    assert_eq!(s.count("steady"), 1);
}

// SessionTests.test_report_env_needs_a_session.
fn test_report_env_needs_a_session() {
    let output = Command::new(HYPERDE)
        .arg("report-env")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("report-env runs from HyperWM"));
    let output = Command::new(HYPERDE)
        .arg("ctl")
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("HYPERDE_SOCKET is not set"));
}

// SessionTests.test_sigterm_ends_the_session.
fn test_sigterm_ends_the_session() {
    let mut s = Session::start(
        "term",
        Options {
            services: vec![(
                "steady",
                r#"echo up >> "$OUT/steady"; exec sleep 1000"#.into(),
                vec![],
            )],
            report: true,
            ..Options::default()
        },
    );
    wait("steady to start", || s.count("steady") == 1);
    let steady = s.pid_of("steady");
    let compositor = s.instance_pid(1);
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&s.child),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    s.wait_exit(Duration::from_secs(20));
    assert!(!alive(steady));
    wait("the compositor to end", || !alive(compositor));
    assert!(s.log().contains("received signal 15, ending the session"));
}

// DevTests.test_shell_options_are_read_anew_when_a_service_starts and
// test_phone_output_is_the_built_in_panel_unless_named: a service started
// again gets the dev table as the files have it then (a change of hyperde.lua
// is followed live), with the built-in panel HyperWM lists when dev names no
// output; a file that fails keeps its last good values.
fn test_shell_options_are_read_anew_when_a_service_starts() {
    let s = Session::start(
        "dev",
        Options {
            services: vec![(
                "shell",
                r#"echo "${HYPER_SHELL_DEBUG:-0} ${HYPER_SHELL_DEV:-0} ${HYPER_SHELL_DISPLAYS:-none}" >> "$OUT/dev"; exec sleep 1000"#.into(),
                vec![],
            )],
            extra: vec!["dev = { enabled = true, shell_debug = true, phone = true }".into()],
            report: true,
            ..Options::default()
        },
    );
    wait("the shell service to start", || s.count("dev") == 1);
    let first = std::fs::read_to_string(s.out.join("dev")).unwrap();
    assert_eq!(first.trim(), r#"1 0 {"eDP-1": {"diagonal": 6.5}}"#);
    let path = s.dir.join("hyperde.lua");
    let text = std::fs::read_to_string(&path).unwrap();
    let reloads = |s: &Session| s.log().matches("settings reloaded").count();
    std::fs::write(
        &path,
        text.replace(
            "shell_debug = true, phone = true",
            "shell_dev = true, phone = true, phone_output = \"HDMI-A-1\"",
        ),
    )
    .unwrap();
    wait("the settings to be reloaded", || reloads(&s) == 1);
    assert!(
        s.log().contains("developer options read anew"),
        "{}",
        s.log()
    );
    assert_eq!(s.ctl(&["shell", "restart"]).0, 0);
    wait("the shell service to restart", || s.count("dev") == 2);
    let second = std::fs::read_to_string(s.out.join("dev")).unwrap();
    assert_eq!(
        second.lines().nth(1).unwrap(),
        r#"0 1 {"HDMI-A-1": {"diagonal": 6.5}}"#
    );
    // A syntax error: the file keeps its last good values.
    std::fs::write(&path, text.replace("enabled = true", "enabled = = true")).unwrap();
    wait("the settings to be reloaded again", || reloads(&s) == 2);
    assert_eq!(s.ctl(&["shell", "restart"]).0, 0);
    wait("the shell service to restart again", || s.count("dev") == 3);
    let third = std::fs::read_to_string(s.out.join("dev")).unwrap();
    assert_eq!(
        third.lines().nth(2).unwrap(),
        r#"0 1 {"HDMI-A-1": {"diagonal": 6.5}}"#,
        "a failing file keeps its last good values"
    );
    assert!(s.log().contains("last good settings kept"), "{}", s.log());
}

// A change of a key read once at the start is logged as applying at the next
// login; the restart policy of a running service applies at once: a service
// that may crash a hundred times is given up on at its next crash once the
// file allows one restart.
fn settings_changes_apply_live_or_at_the_next_login() {
    let s = Session::start(
        "live",
        Options {
            services: vec![(
                "crashy",
                r#"echo x >> "$OUT/crashy"; sleep 0.3; exit 3"#.into(),
                vec!["restart_delay = 0.1", "max_restarts = 100"],
            )],
            report: true,
            ..Options::default()
        },
    );
    wait("crashy to crash twice", || s.count("crashy") >= 3);
    assert_ne!(s.state("crashy"), "failed");
    let path = s.dir.join("hyperde.lua");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace("stop_timeout = 2", "stop_timeout = 3")
            .replace("max_restarts = 100", "max_restarts = 1"),
    )
    .unwrap();
    wait("the settings to be reloaded", || {
        s.log().contains("settings reloaded")
    });
    let log = s.log();
    assert!(
        log.contains("stop_timeout changed: it applies at the next login"),
        "{log}"
    );
    assert!(log.contains("crashy: the restart policy changed"), "{log}");
    wait("crashy to be given up on", || s.state("crashy") == "failed");
}

fn dev_command(
    dir: &Path,
    text: &str,
    signature: Option<(&Path, &str)>,
) -> (serde_json::Value, String) {
    let path = dir.join("dev.lua");
    std::fs::write(&path, text).unwrap();
    let defaults = dir.join("defaults");
    std::fs::create_dir_all(&defaults).unwrap();
    let mut command = Command::new(HYPERDE);
    command
        .arg("--config")
        .arg(&path)
        .arg("dev")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("HYPERDE_DEFAULTS_DIR", &defaults);
    if let Some((runtime, signature)) = signature {
        command
            .env("XDG_RUNTIME_DIR", runtime)
            .env("HYPERWM_INSTANCE_SIGNATURE", signature);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let (report, notes) = stdout.split_once("\n}\n").unwrap();
    (
        serde_json::from_str(&format!("{report}\n}}")).unwrap(),
        notes.to_owned(),
    )
}

// DevTests.test_dev_command_prints_what_the_session_gets and its siblings.
fn test_dev_command_prints_what_the_session_gets() {
    let dir = test_root("devc");
    let (report, notes) = dev_command(
        &dir,
        "hyperde.config{ dev = { enabled = true, shell_debug = true, tablet_mode = \"on\", phone = true, phone_output = \"eDP-1\" } }\n",
        None,
    );
    assert_eq!(report["dev"]["shell_debug"], true);
    assert_eq!(report["tablet_mode"], "on");
    assert_eq!(report["shell_environment"]["HYPER_SHELL_DEBUG"], "1");
    assert_eq!(
        report["shell_environment"]["HYPER_SHELL_DISPLAYS"],
        r#"{"eDP-1": {"diagonal": 6.5}}"#
    );
    assert_eq!(notes, "");

    // test_dev_command_names_an_older_tablet_mode_and_a_disabled_table.
    let (report, notes) = dev_command(
        &dir,
        "hyperde.config{ tablet_mode = \"on\", dev = { phone = true } }\n",
        None,
    );
    assert_eq!(
        report["tablet_mode"], "on",
        "the top-level tablet_mode still holds"
    );
    assert_eq!(report["shell_environment"], serde_json::json!({}));
    assert!(
        notes.contains("tablet_mode in the settings file has moved"),
        "{notes}"
    );
    assert!(notes.contains("enabled is false"), "{notes}");

    // test_dev_command_outside_hyperwm_says_where_the_phone_goes.
    let (report, notes) = dev_command(
        &dir,
        "hyperde.config{ dev = { enabled = true, phone = true } }\n",
        None,
    );
    assert!(
        report["shell_environment"]
            .get("HYPER_SHELL_DISPLAYS")
            .is_none()
    );
    assert!(notes.contains("first built-in panel"), "{notes}");

    // test_dev_command_in_hyperwm_finds_the_built_in_panel: inside HyperWM
    // the panel is looked up (j/monitors lists DP-1 and eDP-1).
    let runtime = dir.join("r");
    std::fs::create_dir_all(&runtime).unwrap();
    let mut fake = Command::new(std::env::current_exe().unwrap())
        .arg("fake-hyperwm")
        .arg("1")
        .env_clear()
        .env("XDG_RUNTIME_DIR", &runtime)
        .spawn()
        .unwrap();
    wait("the fake HyperWM", || {
        runtime.join("hyperwm/hyperwm_1_test/hyperwm.lock").exists()
    });
    let (report, notes) = dev_command(
        &dir,
        "hyperde.config{ dev = { enabled = true, phone = true } }\n",
        Some((&runtime, "hyperwm_1_test")),
    );
    assert_eq!(
        report["shell_environment"]["HYPER_SHELL_DISPLAYS"],
        r#"{"eDP-1": {"diagonal": 6.5}}"#
    );
    assert_eq!(notes, "");
    let _ = fake.kill();
    let _ = fake.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

// The session bus's activation environment is HyperWM's reported one (as
// dbus-update-activation-environment --all sets it), the portals start with
// it, and the accessibility bus is turned on.
fn activation_environment_and_portals() {
    let s = Session::start(
        "act",
        Options {
            extra: vec![
                "portals = true".into(),
                "accessibility = true".into(),
                "env_timeout = 60".into(),
            ],
            report: true,
            services_dir: true,
            a11y: true,
            ..Options::default()
        },
    );
    // The accessibility bus is turned on, as the script's dbus-send did.
    let (_, enabled) = s.a11y.as_ref().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !*enabled.lock().unwrap() {
        assert!(
            Instant::now() < deadline,
            "the accessibility bus is not on:\n{}",
            s.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    wait("the portal to be started", || {
        s.out.join("portal-env").exists()
    });
    let env = wait_for("the portal's environment", Duration::from_secs(10), || {
        let text = std::fs::read_to_string(s.out.join("portal-env")).ok()?;
        text.contains("WAYLAND_DISPLAY").then_some(text)
    });
    assert!(
        env.lines().any(|l| l == "WAYLAND_DISPLAY=wayland-1"),
        "{env}"
    );
    assert!(env.lines().any(|l| l == "DISPLAY=:1"), "{env}");
    assert!(
        env.lines()
            .any(|l| l == "HYPERWM_INSTANCE_SIGNATURE=hyperwm_1_test"),
        "{env}"
    );
    assert!(
        env.lines().any(|l| l == "XDG_CURRENT_DESKTOP=HyperDE"),
        "{env}"
    );
    // The session sets no dconf profile; the packaged defaults' directory
    // passes through.
    assert!(
        !env.lines().any(|l| l.starts_with("DCONF_PROFILE=")),
        "{env}"
    );
    assert!(
        env.lines()
            .any(|l| l == format!("HYPERDE_DEFAULTS_DIR={}", s.dir.join("defaults").display())),
        "{env}"
    );
    assert!(
        s.log()
            .contains("the bus's activation environment has the session's")
    );
}

// Where the bus activates services through a user service manager (dinit
// under turnstile), HyperDE hands it the session's variables too, as
// NAME=VALUE arguments sorted by name, before the portal starts
// (`activation_env_command`; `dinitctl setenv` in a real session).
fn activation_environment_reaches_the_service_manager() {
    let s = Session::start(
        "actenv",
        Options {
            extra: vec![
                "portals = true".into(),
                "env_timeout = 60".into(),
                r#"activation_env_command = { "sh", "-c", "printf '%s\\n' \"$0\" \"$@\" > \"$XDG_RUNTIME_DIR/../out/setenv-args\"" }"#.into(),
            ],
            report: true,
            services_dir: true,
            ..Options::default()
        },
    );
    wait("the portal to be started", || {
        s.out.join("portal-env").exists()
    });
    let args = wait_for(
        "the service manager's environment",
        Duration::from_secs(10),
        || {
            let text = std::fs::read_to_string(s.out.join("setenv-args")).ok()?;
            text.contains("XDG_CURRENT_DESKTOP=").then_some(text)
        },
    );
    assert!(
        args.lines().any(|l| l == "XDG_CURRENT_DESKTOP=HyperDE"),
        "{args}"
    );
    assert!(
        args.lines().any(|l| l == "WAYLAND_DISPLAY=wayland-1"),
        "{args}"
    );
    let lines: Vec<&str> = args.lines().collect();
    let mut sorted = lines.clone();
    sorted.sort_unstable();
    assert_eq!(lines, sorted, "sorted by name");
    let set = std::fs::metadata(s.out.join("setenv-args"))
        .and_then(|m| m.modified())
        .unwrap();
    let portal = std::fs::metadata(s.out.join("portal-env"))
        .and_then(|m| m.modified())
        .unwrap();
    assert!(
        set <= portal,
        "the service manager has the environment before the portal starts"
    );
    assert!(
        s.log()
            .contains("the service manager's activation environment has the session's"),
        "{}",
        s.log()
    );
}

// XDG autostart: the user's directory hides the system's file of the same
// name; hidden entries, entries for other desktops and entries whose TryExec
// is missing stay out; the others start with the session's environment.
fn autostart_entries_start_once() {
    let setup = |dir: &Path| {
        let user = dir.join("config/autostart");
        let system = dir.join("xdg/autostart");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        let out = dir.join("out");
        let entry = |exec: &str, extra: &str| {
            format!("[Desktop Entry]\nType=Application\nName=Test\nExec={exec}\n{extra}")
        };
        let record = |name: &str| {
            format!(
                "sh -c \"echo $WAYLAND_DISPLAY >> {}/{name}\"",
                out.display()
            )
        };
        std::fs::write(user.join("a.desktop"), entry(&record("a-user"), "")).unwrap();
        std::fs::write(system.join("a.desktop"), entry(&record("a-system"), "")).unwrap();
        std::fs::write(
            system.join("b.desktop"),
            entry(&record("b"), "OnlyShowIn=HyperDE;\n"),
        )
        .unwrap();
        std::fs::write(
            system.join("hidden.desktop"),
            entry(&record("hidden"), "Hidden=true\n"),
        )
        .unwrap();
        std::fs::write(
            system.join("kde.desktop"),
            entry(&record("kde"), "OnlyShowIn=KDE;\n"),
        )
        .unwrap();
        std::fs::write(
            system.join("try.desktop"),
            entry(&record("try"), "TryExec=hyperde-test-no-such-program\n"),
        )
        .unwrap();
    };
    let s = Session::start(
        "auto",
        Options {
            extra: vec!["autostart = true".into(), "env_timeout = 60".into()],
            report: true,
            setup: Some(Box::new(setup)),
            ..Options::default()
        },
    );
    wait("the autostart entries", || {
        s.count("a-user") == 1 && s.count("b") == 1
    });
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(s.lines("a-user"), [["wayland-1"]]);
    for missing in ["a-system", "hidden", "kde", "try"] {
        assert_eq!(s.count(missing), 0, "{missing}");
    }
}

/// The shell's dialog and screen shield, as a test plays them.
/// What the dialog was opened with.
type Opened = (EndSessionAction, u32, Vec<OwnedObjectPath>);

#[derive(Clone, Default)]
struct FakeShell {
    opened: Arc<Mutex<Vec<Opened>>>,
}

impl EndSessionDialogHandler for FakeShell {
    fn open(
        &self,
        action: EndSessionAction,
        seconds: u32,
        inhibitors: Vec<OwnedObjectPath>,
    ) -> fdo::Result<()> {
        self.opened
            .lock()
            .unwrap()
            .push((action, seconds, inhibitors));
        Ok(())
    }
    fn close(&self) -> fdo::Result<()> {
        Ok(())
    }
}

struct FakeShield;

impl ScreenShieldHandler for FakeShield {
    fn lock(&self) -> fdo::Result<()> {
        Ok(())
    }
    fn get_active(&self) -> fdo::Result<bool> {
        Ok(true)
    }
    fn set_active(&self, _active: bool) -> fdo::Result<bool> {
        Ok(true)
    }
    fn get_active_time(&self) -> fdo::Result<u32> {
        Ok(7)
    }
}

/// logind's manager, as a test plays it.
#[derive(Clone, Default)]
struct FakeLogind {
    calls: Arc<Mutex<Vec<String>>>,
}

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl FakeLogind {
    fn can_power_off(&self) -> String {
        "yes".into()
    }
    fn can_reboot(&self) -> String {
        "challenge".into()
    }
    fn can_suspend(&self) -> String {
        "yes".into()
    }
    fn power_off(&self, interactive: bool) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("PowerOff {interactive}"));
    }
    fn reboot(&self, interactive: bool) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("Reboot {interactive}"));
    }
    fn suspend(&self, interactive: bool) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("Suspend {interactive}"));
    }
}

fn inhibitor_flags(connection: &Connection, path: &OwnedObjectPath) -> (String, u32, String) {
    let proxy = hyperde_dbus::inhibitor::InhibitorProxyBlocking::builder(connection)
        .path(path.clone())
        .unwrap()
        .build()
        .unwrap();
    (
        proxy.app_id().unwrap(),
        proxy.flags().unwrap(),
        proxy.source().unwrap(),
    )
}

// The inhibitors from every interface in one list, the screen saver relayed
// to the shell, and logging out through the shell's dialog (hyperde-dbus,
// "The end-session flow"; docs/BACKGROUND.md section 3.3 for the end).
fn logout_through_the_dialog() {
    let mut s = Session::start(
        "dlg",
        Options {
            services: vec![(
                "steady",
                r#"echo up >> "$OUT/steady"; exec sleep 1000"#.into(),
                vec![],
            )],
            report: true,
            ..Options::default()
        },
    );
    let shell_connection = s.bus.connect();
    let shell = FakeShell::default();
    shell_connection
        .object_server()
        .at(
            END_SESSION_DIALOG_PATH,
            EndSessionDialogServer::new(shell.clone()),
        )
        .unwrap();
    shell_connection
        .object_server()
        .at(SCREEN_SHIELD_PATH, ScreenShieldServer::new(FakeShield))
        .unwrap();
    shell_connection.request_name(SHELL_BUS_NAME).unwrap();
    let app = s.bus.connect();
    s.wait_running(&app);

    let manager = s.session_manager(&app);
    let cookie = manager
        .inhibit("org.example.Editor", "unsaved file", 1)
        .unwrap();
    assert_ne!(cookie, 0);
    let saver = hyperde_dbus::compat::screensaver::ScreenSaverProxyBlocking::new(&app).unwrap();
    let idle = saver.inhibit("player", "playing").unwrap();
    assert_ne!(idle, cookie);
    let gnome =
        hyperde_dbus::compat::gnome_session::GnomeSessionInhibitProxyBlocking::new(&app).unwrap();
    let suspend = gnome.inhibit("gtk-app", 0, "busy", 4).unwrap();
    assert!(gnome.is_inhibited(4).unwrap());
    let power =
        hyperde_dbus::compat::power_management::PowerManagementInhibitProxyBlocking::new(&app)
            .unwrap();
    assert!(power.has_inhibit().unwrap());
    assert_eq!(manager.inhibited_actions().unwrap(), 1 | 8 | 4);
    assert!(manager.is_inhibited(8).unwrap());
    let paths = manager.get_inhibitors().unwrap();
    assert_eq!(paths.len(), 3);
    assert_eq!(
        inhibitor_flags(&app, &hyperde_dbus::inhibitor::path(cookie)),
        (
            "org.example.Editor".to_owned(),
            1,
            "session-manager".to_owned()
        )
    );
    assert_eq!(
        inhibitor_flags(&app, &hyperde_dbus::inhibitor::path(idle)),
        ("player".to_owned(), 8, "screensaver".to_owned())
    );
    // Only the caller removes its inhibitor.
    let other = s.bus.connect();
    assert!(s.session_manager(&other).uninhibit(cookie).is_err());
    gnome.uninhibit(suspend).unwrap();
    assert!(!power.has_inhibit().unwrap());
    // The screen saver's state is the shell's.
    assert!(saver.get_active().unwrap());
    assert_eq!(saver.get_active_time().unwrap(), 7);

    // Logging out asks the shell, with the inhibitors that hold it back.
    manager.logout(0).unwrap();
    wait("the dialog to open", || {
        !shell.opened.lock().unwrap().is_empty()
    });
    {
        let opened = shell.opened.lock().unwrap();
        assert_eq!(opened[0].0, EndSessionAction::Logout);
        assert_eq!(opened[0].1, 60);
        assert_eq!(opened[0].2, [hyperde_dbus::inhibitor::path(cookie)]);
    }
    end_session_dialog::emit(&shell_connection, DialogSignal::Canceled).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        matches!(s.child.try_wait(), Ok(None)),
        "canceled: the session goes on"
    );
    // A confirmation from anyone but the shell does nothing.
    manager.logout(0).unwrap();
    wait("the dialog to open again", || {
        shell.opened.lock().unwrap().len() == 2
    });
    end_session_dialog::emit(&other, DialogSignal::ConfirmedLogout).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        matches!(s.child.try_wait(), Ok(None)),
        "not the shell: ignored"
    );
    let steady = s.pid_of("steady");
    end_session_dialog::emit(&shell_connection, DialogSignal::ConfirmedLogout).unwrap();
    assert_eq!(s.wait_exit(Duration::from_secs(30)), 0);
    assert!(!alive(steady));
    let log = s.log();
    assert!(
        log.contains("logging out was asked for; ending the session"),
        "{log}"
    );
}

// Power off without a shell: refused while an inhibitor holds it back, done
// at once when none does, the inhibitor ending with its caller; logind is
// asked after the session ended (docs/BACKGROUND.md section 3.3).
fn shutdown_without_a_shell() {
    let mut s = Session::start(
        "off",
        Options {
            services: vec![(
                "steady",
                r#"echo up >> "$OUT/steady"; exec sleep 1000"#.into(),
                vec![],
            )],
            report: true,
            logind: true,
            ..Options::default()
        },
    );
    let logind = FakeLogind::default();
    let system = s.system.as_ref().unwrap().connect();
    system
        .object_server()
        .at("/org/freedesktop/login1", logind.clone())
        .unwrap();
    system.request_name("org.freedesktop.login1").unwrap();
    let app = s.bus.connect();
    s.wait_running(&app);
    let manager = s.session_manager(&app);
    assert!(manager.can_shutdown().unwrap());
    assert!(
        manager.can_reboot().unwrap(),
        "challenge counts as possible"
    );

    // Suspending, not inhibited, needs no dialog and keeps the session.
    manager.suspend().unwrap();
    wait("logind to suspend", || {
        logind
            .calls
            .lock()
            .unwrap()
            .contains(&"Suspend false".to_owned())
    });
    assert!(matches!(s.child.try_wait(), Ok(None)));

    // An inhibitor and no shell: refused.
    let holder = s.bus.connect();
    s.session_manager(&holder)
        .inhibit("burner", "writing a disc", 1)
        .unwrap();
    assert!(manager.shutdown().is_err());
    assert!(matches!(s.child.try_wait(), Ok(None)));
    // Its caller leaves the bus: the inhibitor ends.
    drop(holder);
    wait("the inhibitor to end", || {
        manager.inhibited_actions().ok() == Some(0)
    });

    let steady = s.pid_of("steady");
    let compositor = s.instance_pid(1);
    manager.shutdown().unwrap();
    assert_eq!(s.wait_exit(Duration::from_secs(30)), 0);
    assert!(!alive(steady));
    assert!(!alive(compositor));
    assert!(
        logind
            .calls
            .lock()
            .unwrap()
            .contains(&"PowerOff false".to_owned())
    );
}

// The standalone mode: no shell, so no autostart, no accessibility and no
// background state; the compositor gets no shell's variables.
fn standalone_mode() {
    let s = Session::start(
        "alone",
        Options {
            services: vec![(
                "steady",
                r#"echo "$HYPERDE_MODE ${HYPERDE_SHELL:-none} ${DCONF_PROFILE:-none}" >> "$OUT/steady"; exec sleep 1000"#.into(),
                vec![],
            )],
            extra: vec!["env_timeout = 0.5".into()],
            report: false,
            standalone: true,
            ..Options::default()
        },
    );
    wait("steady to start", || s.count("steady") == 1);
    assert_eq!(s.lines("steady")[0], ["standalone", "none", "none"]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !s.requests().iter().any(|r| r.contains(" background")),
        "{:?}",
        s.requests()
    );
    assert!(s.log().contains("standalone mode"));
}

// A login session without a session bus: HyperDE starts one and hands it on.
fn own_session_bus() {
    let s = Session::start(
        "own",
        Options {
            services: vec![(
                "steady",
                r#"echo "${DBUS_SESSION_BUS_ADDRESS:-none}" >> "$OUT/steady"; exec sleep 1000"#
                    .into(),
                vec![],
            )],
            extra: vec!["env_timeout = 0.5".into()],
            report: false,
            own_bus: true,
            ..Options::default()
        },
    );
    wait("steady to start", || s.count("steady") == 1);
    let address = s.lines("steady")[0][0].clone();
    assert!(address.starts_with("unix:path="), "{address}");
    assert!(s.log().contains("started the session bus"));
    // It answers as HyperDE.
    let connection = connection::Builder::address(address.as_str())
        .unwrap()
        .build()
        .unwrap();
    s.wait_running(&connection);
}

/// `org.hyperde.Memory1`, as a test plays it: zram is up, and every
/// `ProtectProcesses` request is recorded.
#[derive(Clone, Default)]
struct FakeMemory {
    protected: Arc<Mutex<Vec<Vec<u32>>>>,
    /// The cgroup `DelegateCgroup` answers with (none: the method is not
    /// offered, as with a helper of contract 1.4), and how often it was
    /// asked.
    delegate: Arc<Mutex<Option<String>>>,
    delegate_calls: Arc<Mutex<Vec<Option<String>>>>,
    /// How long `DelegateCgroup` takes to answer (a helper being started,
    /// or one that does not answer).
    delegate_delay: Arc<Mutex<Duration>>,
}

impl FakeMemory {
    fn protected(&self) -> Vec<u32> {
        self.protected
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .copied()
            .collect()
    }
}

impl MemoryHandler for FakeMemory {
    fn config(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        Ok(HashMap::new())
    }
    fn set_config(
        &self,
        _: Option<String>,
        _: HashMap<String, OwnedValue>,
    ) -> fdo::Result<HashMap<String, OwnedValue>> {
        Err(fdo::Error::AccessDenied(
            "the stand-in keeps its configuration".into(),
        ))
    }
    fn stats(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        Ok(HashMap::new())
    }
    fn protect_processes(&self, _: Option<String>, pids: Vec<u32>) -> fdo::Result<()> {
        self.protected.lock().unwrap().push(pids);
        Ok(())
    }
    fn delegate_cgroup(&self, caller: Option<String>) -> fdo::Result<HashMap<String, OwnedValue>> {
        self.delegate_calls.lock().unwrap().push(caller);
        let delay = *self.delegate_delay.lock().unwrap();
        std::thread::sleep(delay);
        let Some(path) = self.delegate.lock().unwrap().clone() else {
            return Err(fdo::Error::NotSupported(
                "the stand-in has no delegation".into(),
            ));
        };
        Ok(HashMap::from([
            (
                "path".to_owned(),
                OwnedValue::try_from(zbus::zvariant::Value::from(path)).unwrap(),
            ),
            (
                "warnings".to_owned(),
                OwnedValue::try_from(zbus::zvariant::Value::new(vec![
                    "the controller io is not available".to_owned(),
                ]))
                .unwrap(),
            ),
        ]))
    }
    fn active(&self) -> bool {
        true
    }
}

// The compositor, the shell in its process and HyperDE get a moderately
// negative oom_score_adj from the root helper when the session starts, and a
// compositor that HyperWM's watchdog started again after a crash gets it
// too (docs/BACKGROUND.md section 3.6, layer 5).
fn the_sessions_processes_are_protected() {
    let memory = FakeMemory::default();
    let s = Session::start(
        "oom",
        Options {
            report: true,
            logind: true,
            memory: Some(memory.clone()),
            ..Options::default()
        },
    );
    let hyperde = s.child.id();
    let first = s.instance_pid(1) as u32;
    wait("HyperDE and the compositor to be protected", || {
        let pids = memory.protected();
        pids.contains(&hyperde) && pids.contains(&first)
    });
    s.trigger(1, "crash");
    let second = s.instance_pid(2) as u32;
    wait("the new compositor to be protected", || {
        memory.protected().contains(&second)
    });
    assert!(
        s.log().contains("protected against the OOM killer"),
        "{}",
        s.log()
    );
    // Every request names few processes (the helper takes at most 16).
    assert!(
        memory
            .protected
            .lock()
            .unwrap()
            .iter()
            .all(|r| !r.is_empty() && r.len() <= 16)
    );
}

// docs/BACKGROUND.md section 7: the session asks the root helper for a
// delegated cgroup subtree before the apps' setup, and the apps' layout is made
// in the cgroup the helper names (the stand-in names `/delegated`, which exists
// in the test's cgroup tree; the configured `/hyperde` is not used). Without a
// delegation the session runs and the helper's refusal is a warning; a
// configured `cgroup-root` is the owner's own and the helper is not asked.
fn the_session_asks_for_a_delegated_cgroup_before_the_apps_setup() {
    let memory = FakeMemory::default();
    *memory.delegate.lock().unwrap() = Some("/delegated".into());
    let s = Session::start(
        "delegate",
        Options {
            report: true,
            logind: true,
            memory: Some(memory.clone()),
            delegated_root: true,
            setup: Some(Box::new(|dir: &Path| {
                std::fs::create_dir_all(dir.join("cg/delegated")).unwrap()
            })),
            ..Options::default()
        },
    );
    wait("the apps' layout in the delegated cgroup", || {
        s.dir.join("cg/delegated/apps").is_dir()
    });
    assert!(s.dir.join("cg/delegated/session").is_dir());
    assert!(s.dir.join("cg/delegated/compositor").is_dir());
    assert!(!s.dir.join("cg/hyperde/apps").exists());
    assert_eq!(memory.delegate_calls.lock().unwrap().len(), 1);
    assert!(
        s.log()
            .contains("cgroup /delegated is delegated to the session"),
        "{}",
        s.log()
    );
    assert!(
        s.log()
            .contains("cgroup delegation: the controller io is not available"),
        "{}",
        s.log()
    );
}

fn a_helper_that_delegates_nothing_is_a_warning() {
    let memory = FakeMemory::default();
    let s = Session::start(
        "delegate-none",
        Options {
            report: true,
            logind: true,
            memory: Some(memory.clone()),
            delegated_root: true,
            ..Options::default()
        },
    );
    wait("the warning", || {
        s.log()
            .contains("the privileged helper delegated no cgroup subtree")
    });
    // The apps' setup then looks for the session's own cgroup (the private
    // procfs has none) and says so; the session runs.
    wait("the apps' warning", || {
        s.log().contains("background apps run without cgroups")
    });
    let app = s.bus.connect();
    s.wait_running(&app);
}

// The 25 s wait at login: the session start does not wait for the root
// helper's delegation beyond a short bound (DELEGATION_WAIT, 500 ms). A
// helper that does not answer (here: within the test) leaves the compositor
// starting within about a second, and the session runs.
fn a_helper_that_does_not_answer_does_not_hold_up_the_compositor() {
    let memory = FakeMemory::default();
    *memory.delegate.lock().unwrap() = Some("/delegated".into());
    *memory.delegate_delay.lock().unwrap() = Duration::from_secs(40);
    let s = Session::start(
        "delegate-silent",
        Options {
            report: true,
            logind: true,
            memory: Some(memory.clone()),
            delegated_root: true,
            setup: Some(Box::new(|dir: &Path| {
                std::fs::create_dir_all(dir.join("cg/delegated")).unwrap()
            })),
            ..Options::default()
        },
    );
    let started = Instant::now();
    wait_for("the compositor to start", Duration::from_secs(5), || {
        s.log().contains("compositor started").then_some(())
    });
    let took = started.elapsed();
    assert!(took < Duration::from_millis(1500), "{took:?}\n{}", s.log());
    assert!(
        s.log()
            .contains("the privileged helper has not answered within 500 ms"),
        "{}",
        s.log()
    );
    assert_eq!(memory.delegate_calls.lock().unwrap().len(), 1);
    let app = s.bus.connect();
    s.wait_running(&app);
    // Nothing was set up in the cgroup the helper has not named yet.
    assert!(!s.dir.join("cg/delegated/apps").exists());
}

// A helper that answers after the compositor started (one the bus had to
// start): the layout is made in the delegated cgroup then, and the
// compositor that already runs goes to its leaf.
fn a_late_delegation_is_applied_after_the_compositor_started() {
    let memory = FakeMemory::default();
    *memory.delegate.lock().unwrap() = Some("/delegated".into());
    *memory.delegate_delay.lock().unwrap() = Duration::from_secs(2);
    let s = Session::start(
        "delegate-late",
        Options {
            report: true,
            logind: true,
            memory: Some(memory.clone()),
            delegated_root: true,
            setup: Some(Box::new(|dir: &Path| {
                std::fs::create_dir_all(dir.join("cg/delegated")).unwrap()
            })),
            ..Options::default()
        },
    );
    let started = Instant::now();
    wait_for("the compositor to start", Duration::from_secs(5), || {
        s.log().contains("compositor started").then_some(())
    });
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}\n{}",
        started.elapsed(),
        s.log()
    );
    wait("the apps' layout in the delegated cgroup", || {
        s.dir.join("cg/delegated/apps").is_dir()
    });
    assert!(s.dir.join("cg/delegated/session").is_dir());
    let log = s.log();
    let compositor = log.find("compositor started").unwrap();
    let delegated = log
        .find("cgroup /delegated is delegated to the session")
        .unwrap_or_else(|| panic!("{log}"));
    assert!(compositor < delegated, "{log}");
    assert!(
        log.contains("the background apps' cgroups are set up"),
        "{log}"
    );
    assert!(
        !log.contains("background apps run without cgroups"),
        "{log}"
    );
    // The compositor (the watchdog HyperDE started, and the instance below
    // it) is placed in its leaf.
    let instance = s.instance_pid(1) as u32;
    let placed = |pid: u32| {
        std::fs::read_to_string(s.dir.join("cg/delegated/compositor/cgroup.procs"))
            .unwrap_or_default()
            .split_whitespace()
            .any(|p| p.parse() == Ok(pid))
    };
    wait("the compositor in its leaf", || placed(instance));
    assert_eq!(memory.delegate_calls.lock().unwrap().len(), 1);
}

fn a_configured_cgroup_root_is_not_delegated() {
    let memory = FakeMemory::default();
    *memory.delegate.lock().unwrap() = Some("/delegated".into());
    let s = Session::start(
        "delegate-configured",
        Options {
            report: true,
            logind: true,
            memory: Some(memory.clone()),
            ..Options::default()
        },
    );
    wait("the apps' layout in the configured cgroup", || {
        s.dir.join("cg/hyperde/apps").is_dir()
    });
    assert!(memory.delegate_calls.lock().unwrap().is_empty());
    assert!(
        !s.log().contains("is delegated to the session"),
        "{}",
        s.log()
    );
}

// Without the helper on the system bus the session runs; the missing
// protection is a warning.
fn a_missing_memory_helper_is_a_warning() {
    let s = Session::start(
        "oom-none",
        Options {
            services: vec![(
                "steady",
                r#"echo up >> "$OUT/steady"; exec sleep 1000"#.into(),
                vec![],
            )],
            report: true,
            logind: true,
            ..Options::default()
        },
    );
    wait("the warning", || {
        s.log().contains("cannot protect processes")
    });
    // No PipeWire either: a warning too, and the session runs.
    assert!(s.log().contains("PipeWire is not up yet"), "{}", s.log());
    let app = s.bus.connect();
    s.wait_running(&app);
    wait("steady to start", || s.count("steady") == 1);
}

// The background apps' worker is woken by a PSI trigger on the system's
// memory pressure (docs/BACKGROUND.md section 3.6), and a watcher follows
// PipeWire's streams for the spare rule (section 3.5) through the login
// session's PIPEWIRE_REMOTE. The private procfs's pressure file takes the
// trigger as the kernel does: "some <stall µs> <window µs>" with the
// defaults of 50 ms within the 2 s window that needs no capability
// (crates/hyperde/src/apps/config.rs; docs/BACKGROUND.md section 7). The
// stand-in PipeWire only checks that a client says hello: core (id 0),
// method 1 (PipeWire 1.6.12's native protocol, PW_CORE_METHOD_HELLO).
fn the_background_apps_follow_memory_pressure_and_pipewire() {
    let listener: Arc<Mutex<Option<UnixListener>>> = Arc::default();
    let slot = listener.clone();
    let mut s = Session::start(
        "psi",
        Options {
            report: true,
            setup: Some(Box::new(move |dir: &Path| {
                std::fs::create_dir_all(dir.join("proc/pressure")).unwrap();
                std::fs::write(dir.join("proc/pressure/memory"), "").unwrap();
                let socket = UnixListener::bind(dir.join("pipewire-0")).unwrap();
                socket.set_nonblocking(true).unwrap();
                *slot.lock().unwrap() = Some(socket);
            })),
            ..Options::default()
        },
    );
    let pressure = s.dir.join("proc/pressure/memory");
    wait("the PSI trigger", || {
        std::fs::read(&pressure).unwrap_or_default() == b"some 50000 2000000\0"
    });
    let socket = listener.lock().unwrap().take().unwrap();
    let mut stream = wait_for(
        "HyperDE to connect to PipeWire",
        Duration::from_secs(20),
        || socket.accept().ok().map(|(stream, _)| stream),
    );
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut header = [0u8; 16];
    stream.read_exact(&mut header).unwrap();
    let id = u32::from_ne_bytes(header[0..4].try_into().unwrap());
    let opcode = u32::from_ne_bytes(header[4..8].try_into().unwrap()) >> 24;
    assert_eq!((id, opcode), (0, 1));
    drop(stream);
    assert!(
        !s.log().contains("no memory pressure trigger"),
        "{}",
        s.log()
    );
    assert!(!s.log().contains("PipeWire is not up yet"), "{}", s.log());
    // The end of the session stops the worker and its trigger and joins
    // them: a thread that kept running would hold the session past the
    // wait.
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&s.child),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    s.wait_exit(Duration::from_secs(30));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("fake-watchdog") => fake_watchdog(),
        Some("fake-hyperwm") => fake_hyperwm(args.get(2).and_then(|g| g.parse().ok()).unwrap_or(1)),
        _ => {}
    }
    type Test = (&'static str, fn());
    let tests: Vec<Test> = vec![
        ("test_supervision_and_control", test_supervision_and_control),
        (
            "test_a_missing_optional_program_is_left_out",
            test_a_missing_optional_program_is_left_out,
        ),
        (
            "test_services_start_without_a_report_and_restart_when_it_comes",
            test_services_start_without_a_report_and_restart_when_it_comes,
        ),
        (
            "test_the_request_goes_through_the_exec_dispatcher",
            test_the_request_goes_through_the_exec_dispatcher,
        ),
        (
            "test_bad_requests_leave_the_session_running",
            test_bad_requests_leave_the_session_running,
        ),
        (
            "test_report_env_needs_a_session",
            test_report_env_needs_a_session,
        ),
        (
            "test_sigterm_ends_the_session",
            test_sigterm_ends_the_session,
        ),
        (
            "test_shell_options_are_read_anew_when_a_service_starts",
            test_shell_options_are_read_anew_when_a_service_starts,
        ),
        (
            "test_dev_command_prints_what_the_session_gets",
            test_dev_command_prints_what_the_session_gets,
        ),
        (
            "activation_environment_and_portals",
            activation_environment_and_portals,
        ),
        (
            "activation_environment_reaches_the_service_manager",
            activation_environment_reaches_the_service_manager,
        ),
        ("autostart_entries_start_once", autostart_entries_start_once),
        ("logout_through_the_dialog", logout_through_the_dialog),
        ("shutdown_without_a_shell", shutdown_without_a_shell),
        ("standalone_mode", standalone_mode),
        (
            "settings_changes_apply_live_or_at_the_next_login",
            settings_changes_apply_live_or_at_the_next_login,
        ),
        ("own_session_bus", own_session_bus),
        (
            "the_sessions_processes_are_protected",
            the_sessions_processes_are_protected,
        ),
        (
            "a_missing_memory_helper_is_a_warning",
            a_missing_memory_helper_is_a_warning,
        ),
        (
            "the_session_asks_for_a_delegated_cgroup_before_the_apps_setup",
            the_session_asks_for_a_delegated_cgroup_before_the_apps_setup,
        ),
        (
            "a_helper_that_delegates_nothing_is_a_warning",
            a_helper_that_delegates_nothing_is_a_warning,
        ),
        (
            "a_helper_that_does_not_answer_does_not_hold_up_the_compositor",
            a_helper_that_does_not_answer_does_not_hold_up_the_compositor,
        ),
        (
            "a_late_delegation_is_applied_after_the_compositor_started",
            a_late_delegation_is_applied_after_the_compositor_started,
        ),
        (
            "a_configured_cgroup_root_is_not_delegated",
            a_configured_cgroup_root_is_not_delegated,
        ),
        (
            "the_background_apps_follow_memory_pressure_and_pipewire",
            the_background_apps_follow_memory_pressure_and_pipewire,
        ),
    ];
    let filters: Vec<&str> = args
        .iter()
        .skip(1)
        .map(String::as_str)
        .filter(|a| !a.starts_with('-'))
        .collect();
    if args.iter().any(|a| a == "--list") {
        for (name, _) in &tests {
            println!("{name}: test");
        }
        return;
    }
    if args.iter().any(|a| a == "--ignored") {
        println!("test result: ok. 0 passed; 0 failed; 0 ignored");
        return;
    }
    let exact = args.iter().any(|a| a == "--exact");
    let selected: Vec<&Test> = tests
        .iter()
        .filter(|(name, _)| {
            filters.is_empty()
                || filters
                    .iter()
                    .any(|f| if exact { name == f } else { name.contains(f) })
        })
        .collect();
    println!("\nrunning {} tests", selected.len());
    let mut failed = Vec::new();
    for (name, test) in &selected {
        let result = std::panic::catch_unwind(test);
        if result.is_ok() {
            println!("test {name} ... ok");
        } else {
            println!("test {name} ... FAILED");
            failed.push(*name);
        }
    }
    let passed = selected.len() - failed.len();
    if failed.is_empty() {
        println!(
            "\ntest result: ok. {passed} passed; 0 failed; 0 ignored; 0 measured; {} filtered out\n",
            tests.len() - selected.len()
        );
    } else {
        println!("\nfailures:\n    {}", failed.join("\n    "));
        println!(
            "\ntest result: FAILED. {passed} passed; {} failed; 0 ignored; 0 measured; {} filtered out\n",
            failed.len(),
            tests.len() - selected.len()
        );
        std::process::exit(101);
    }
}
