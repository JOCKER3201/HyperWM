// HyperWM tests of the unit portal.
//
// Every case runs a whole portal (`hyperwm_portal::run`) on its own thread
// against private resources: a dbus-daemon this test starts (stopped by its
// PID), a fake compositor over a socketpair (tests/portal/compositor.rs), a
// fake PipeWire stream and a fake allocator (tests/portal/fakes.rs), and
// this binary itself as the share picker and as grim, slurp, the colour
// picker and hyperctl (tests/portal/roles.rs) in a private PATH. The portal
// gets its own environment (runtime directory, PATH, display name) through
// PortalOptions; the user's session, buses, compositor and PipeWire are
// never contacted.
//
// Expected values come from the portal specification's signatures, the
// documented results, restore data, picker lists and selection syntax, frame
// metadata, and the fake compositor's fixed answers.

#[path = "portal/bus.rs"]
mod bus;
#[path = "portal/compositor.rs"]
mod compositor;
#[path = "portal/fakes.rs"]
mod fakes;
#[path = "portal/roles.rs"]
mod roles;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hyperwm_pipewire_stream::BufferMemory;
use hyperwm_portal::shared::dmabuf_allocator::IDmabufAllocator;
use hyperwm_portal::shared::stream_backend::IStreamFactory;
use hyperwm_portal::{BUS_NAME, PortalControl, PortalOptions};
use zbus::blocking::Connection;
use zbus::message::Message;
use zbus::zvariant::{ObjectPath, OwnedValue, StructureBuilder, Value};

use compositor::{Command, FakeCompositor, Features};
use fakes::{FakeAllocator, FakeStreamFactory, SharedLog, StreamLog};

const OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENCAST: &str = "org.freedesktop.impl.portal.ScreenCast";
const SCREENSHOT: &str = "org.freedesktop.impl.portal.Screenshot";
const SHORTCUTS: &str = "org.freedesktop.impl.portal.GlobalShortcuts";
const INPUT_CAPTURE: &str = "org.freedesktop.impl.portal.InputCapture";
const SESSION: &str = "org.freedesktop.impl.portal.Session";

type Results = HashMap<String, OwnedValue>;

/// How one case sets its portal up.
#[derive(Default)]
struct Setup {
    features: Features,
    picker_select: &'static str,
    picker_flags: &'static str,
    /// Use `portal.screencopy.custom_picker_binary` instead of the default
    /// picker.
    custom_picker: bool,
    /// Tools on the private PATH besides the default picker.
    tools: &'static [&'static str],
    /// Statements of the portal's hyperde.lua.
    config: &'static str,
    allocator: bool,
    /// The allocator exists but every allocation fails.
    allocator_fails: bool,
}

struct Env {
    dir: PathBuf,
    bus: Option<bus::Bus>,
    compositor: Option<FakeCompositor>,
    streams: SharedLog,
    portal: Option<JoinHandle<i32>>,
    control: PortalControl,
    conn: Connection,
}

fn case_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("portal-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn options_for(
    dir: &Path,
    setup: &Setup,
    bus_address: &str,
    wayland_fd: std::os::fd::OwnedFd,
    streams: SharedLog,
) -> PortalOptions {
    let exe = std::env::current_exe().unwrap();
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let runtime = dir.join("runtime");
    std::fs::create_dir_all(&runtime).unwrap();
    for tool in setup
        .tools
        .iter()
        .chain(["hyperwm-share-picker", "hyperctl"].iter())
    {
        let _ = std::os::unix::fs::symlink(&exe, bin.join(tool));
    }

    let mut config = String::new();
    if setup.custom_picker {
        config += &format!(
            "hyperde.config{{ portal = {{ screencopy = {{ custom_picker_binary = {:?} }} }} }}\n",
            exe.display().to_string()
        );
    }
    config += setup.config;
    let config_path = dir.join("hyperde.lua");
    std::fs::write(&config_path, config).unwrap();
    let defaults = dir.join("defaults");
    std::fs::create_dir_all(&defaults).unwrap();

    let mut environment: HashMap<String, Option<String>> = HashMap::new();
    let mut set = |k: &str, v: Option<String>| {
        environment.insert(k.to_owned(), v);
    };
    set("PATH", Some(bin.display().to_string()));
    set("XDG_RUNTIME_DIR", Some(runtime.display().to_string()));
    set("FAKE_PORTAL_DIR", Some(dir.display().to_string()));
    set("FAKE_PORTAL_ROLE", Some("picker".into()));
    set("FAKE_PICKER_SELECT", Some(setup.picker_select.into()));
    set("FAKE_PICKER_FLAGS", Some(setup.picker_flags.into()));
    set("WAYLAND_DISPLAY", Some("wayland-test".into()));
    set("XCURSOR_SIZE", None);
    set("HYPERWM_INSTANCE_SIGNATURE", Some("test-signature".into()));
    set("XDG_CURRENT_DESKTOP", Some("HyperWM".into()));
    set("HOME", Some(dir.display().to_string()));
    set(
        "XDG_CONFIG_HOME",
        Some(dir.join("config").display().to_string()),
    );
    set("PIPEWIRE_REMOTE", None);
    set("PIPEWIRE_RUNTIME_DIR", None);
    // The settings: the test's hyperde.lua, no packaged defaults, a private
    // state directory.
    set("HYPERDE_DEFAULTS_DIR", Some(defaults.display().to_string()));
    set(
        "HYPERDE_STATE_DIR",
        Some(dir.join("state").display().to_string()),
    );
    set("HYPERDE_CONFIG_DIR", None);
    set("HYPERDE_MODE", None);
    set("HYPERDE_SAFE_MODE", None);

    let allocator = setup.allocator;
    let allocator_fails = setup.allocator_fails;
    PortalOptions {
        dbus_address: Some(bus_address.to_owned()),
        bus_name: BUS_NAME.to_owned(),
        wayland_fd: Some(wayland_fd),
        config_path: Some(config_path),
        environment,
        stream_factory: Some(Box::new(move || {
            Rc::new(FakeStreamFactory { log: streams }) as Rc<dyn IStreamFactory>
        })),
        allocator_factory: Some(Box::new(move |dev| {
            allocator.then(|| {
                Rc::new(FakeAllocator {
                    dev,
                    fail: allocator_fails,
                }) as Rc<dyn IDmabufAllocator>
            })
        })),
        take_signals: false,
        control: None,
        on_terminate: None,
    }
}

impl Env {
    fn start(name: &str, setup: Setup) -> Option<Env> {
        let dir = case_dir(name);
        let Some(bus) = bus::Bus::start(&dir.join("dbus")) else {
            eprintln!("    skipped: no dbus-daemon");
            return None;
        };
        let (compositor, fd) = FakeCompositor::start(setup.features);
        let streams: SharedLog = Arc::new(Mutex::new(StreamLog::default()));
        let mut options = options_for(&dir, &setup, &bus.address, fd, streams.clone());
        let (tx, rx) = channel();
        options.control = Some(tx);
        let portal = std::thread::Builder::new()
            .name("portal".into())
            .spawn(move || hyperwm_portal::run(options))
            .unwrap();
        let control = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("the portal starts serving");
        let conn = zbus::blocking::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .build()
            .unwrap();
        Some(Env {
            dir,
            bus: Some(bus),
            compositor: Some(compositor),
            streams,
            portal: Some(portal),
            control,
            conn,
        })
    }

    fn compositor(&self) -> &FakeCompositor {
        self.compositor.as_ref().unwrap()
    }

    fn call_raw<B>(&self, iface: &str, method: &str, body: &B) -> zbus::Result<Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.conn
            .call_method(Some(BUS_NAME), OBJECT_PATH, Some(iface), method, body)
    }

    fn call<B>(&self, iface: &str, method: &str, body: &B) -> (u32, Results)
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let reply = self.call_raw(iface, method, body).unwrap();
        reply.body().deserialize().unwrap()
    }

    fn property(&self, iface: &str, name: &str) -> OwnedValue {
        let proxy = zbus::blocking::fdo::PropertiesProxy::builder(&self.conn)
            .destination(BUS_NAME)
            .unwrap()
            .path(OBJECT_PATH)
            .unwrap()
            .build()
            .unwrap();
        proxy
            .get(zbus::names::InterfaceName::try_from(iface).unwrap(), name)
            .unwrap()
    }

    fn picker_calls(&self) -> Vec<HashMap<String, String>> {
        let text = std::fs::read_to_string(self.dir.join("picker-calls.txt")).unwrap_or_default();
        text.split("CALL\n")
            .filter(|c| !c.is_empty())
            .map(|call| {
                call.lines()
                    .filter_map(|l| l.split_once('='))
                    .map(|(k, v)| {
                        (
                            k.to_owned(),
                            String::from_utf8_lossy(&roles::unhex(v)).into_owned(),
                        )
                    })
                    .collect()
            })
            .collect()
    }

    fn tool_calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("tool-calls.txt"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn streams(&self) -> std::sync::MutexGuard<'_, StreamLog> {
        self.streams.lock().unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // Never panic here: a failed assertion is unwinding already.
        self.control.terminate();
        if let Some(portal) = self.portal.take()
            && portal.join().is_err()
        {
            eprintln!("    the portal thread panicked");
        }
        self.compositor.take();
        self.bus.take();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Collects the signals `member` of `interface` from the portal's bus.
fn watch(conn: &Connection, interface: &'static str, member: &'static str) -> Receiver<Message> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(interface)
        .unwrap()
        .member(member)
        .unwrap()
        .build();
    let iterator = zbus::blocking::MessageIterator::for_match_rule(rule, conn, Some(64)).unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for msg in iterator.flatten() {
            if tx.send(msg).is_err() {
                break;
            }
        }
    });
    rx
}

fn path(s: &str) -> ObjectPath<'_> {
    ObjectPath::try_from(s).unwrap()
}

fn u32_of(v: &OwnedValue) -> u32 {
    u32::try_from(v).unwrap()
}

fn str_of(v: &OwnedValue) -> String {
    String::try_from(v.try_clone().unwrap()).unwrap()
}

fn empty() -> HashMap<&'static str, Value<'static>> {
    HashMap::new()
}

const REQ: &str = "/org/freedesktop/portal/desktop/request/1_1/t";
const SES: &str = "/org/freedesktop/portal/desktop/session/1_1/s";

fn create_session(env: &Env, n: u32) -> (u32, Results) {
    env.call(
        SCREENCAST,
        "CreateSession",
        &(
            path(&format!("{REQ}{n}")),
            path(&format!("{SES}{n}")),
            "org.example.App",
            empty(),
        ),
    )
}

fn select_sources(env: &Env, n: u32, options: HashMap<&str, Value<'_>>) -> (u32, Results) {
    env.call(
        SCREENCAST,
        "SelectSources",
        &(
            path(&format!("{REQ}{n}s")),
            path(&format!("{SES}{n}")),
            "org.example.App",
            options,
        ),
    )
}

fn start(env: &Env, n: u32) -> (u32, Results) {
    env.call(
        SCREENCAST,
        "Start",
        &(
            path(&format!("{REQ}{n}t")),
            path(&format!("{SES}{n}")),
            "org.example.App",
            "",
            empty(),
        ),
    )
}

fn close_session(env: &Env, n: u32) {
    env.conn
        .call_method(
            Some(BUS_NAME),
            format!("{SES}{n}").as_str(),
            Some(SESSION),
            "Close",
            &(),
        )
        .unwrap();
}

/// The `streams` entry of Start's results: (node id, properties).
fn stream_of(results: &Results) -> (u32, Results) {
    let value = results["streams"].try_clone().unwrap();
    let streams: Vec<(u32, Results)> = Vec::try_from(value).unwrap();
    assert_eq!(streams.len(), 1);
    let (node, props) = streams.into_iter().next().unwrap();
    (node, props)
}

/// `restore_data`: (issuer, version, a{sv}).
fn restore_of(results: &Results) -> (String, u32, Results) {
    let value = Value::from(results["restore_data"].try_clone().unwrap());
    let Value::Structure(s) = value else {
        panic!("restore_data is not a structure")
    };
    assert_eq!(s.signature().to_string(), "(suv)");
    let fields = s.into_fields();
    let issuer = String::try_from(fields[0].try_clone().unwrap()).unwrap();
    let version = u32::try_from(&fields[1]).unwrap();
    let mut inner = fields[2].try_clone().unwrap();
    while let Value::Value(v) = inner {
        inner = *v;
    }
    let map: Results = HashMap::try_from(inner).unwrap();
    (issuer, version, map)
}

fn restore_value(version: u32, issuer: &str, data: Value<'static>) -> Value<'static> {
    Value::Structure(
        StructureBuilder::new()
            .add_field(issuer.to_owned())
            .add_field(version)
            .append_field(Value::Value(Box::new(data)))
            .build()
            .unwrap(),
    )
}

// ---------------------------------------------------------------- cases --

fn screencast_output_with_picker() {
    let Some(env) = Env::start(
        "output",
        Setup {
            picker_select: "screen:DP-1",
            picker_flags: "r",
            ..Default::default()
        },
    ) else {
        return;
    };

    assert_eq!(create_session(&env, 1), (0, HashMap::new()));
    let mut options = empty();
    options.insert("cursor_mode", Value::U32(2));
    options.insert("persist_mode", Value::U32(2));
    let (response, _) = select_sources(&env, 1, options);
    assert_eq!(response, 0);

    let calls = env.picker_calls();
    assert_eq!(calls.len(), 1, "the picker ran once");
    let call = &calls[0];
    assert_eq!(call["ARGS"], "");
    assert_eq!(call["HYPERWM_OUTPUT_SHARING_LIST"], "4:DP-1:0:0:64:32;");
    let windows =
        hyperwm_portal::picker_data::parse_window_list(&call["HYPERWM_WINDOW_SHARING_LIST"]);
    assert_eq!(windows.len(), 2);
    assert_eq!(
        (windows[0].window_class.as_str(), windows[0].title.as_str()),
        ("kitty", "Terminal")
    );
    assert_eq!(
        (windows[1].window_class.as_str(), windows[1].title.as_str()),
        ("firefox", "Web")
    );
    // The window addresses come from the toplevel mapping.
    assert!(
        call["HYPERWM_WINDOW_SHARING_LIST"]
            .contains(&format!("[HE>]{}[HA>]", compositor::WINDOW_ADDRESSES[0]))
    );
    assert_eq!(
        call["HYPERWM_WORKSPACE_SHARING_LIST_V3"],
        "1[HN>]1:1[HM>]1:4:DP-1[HE>]2[HN>]3:dev[HM>]1:4:DP-1[HE>]"
    );
    assert_eq!(call["HYPERWM_WORKSPACE_SHARING_LIST_V2"], "1:1:1;3:dev:2;");
    assert_eq!(call["HYPERWM_WORKSPACE_SHARING_LIST"], "1[HN>]dev[HN>]");
    assert_eq!(call["WAYLAND_DISPLAY"], "wayland-test");
    assert_eq!(call["XCURSOR_SIZE"], "24");
    assert_eq!(call["HYPERWM_INSTANCE_SIGNATURE"], "test-signature");
    assert!(
        !call.contains_key("QT_QPA_PLATFORM"),
        "only a custom picker gets QT_QPA_PLATFORM"
    );

    let (response, results) = start(&env, 1);
    assert_eq!(response, 0);
    assert_eq!(u32_of(&results["source_type"]), 1);
    assert_eq!(u32_of(&results["persist_mode"]), 2);
    let (node, props) = stream_of(&results);
    assert_eq!(node, fakes::NODE_ID);
    assert_eq!(
        <(i32, i32)>::try_from(props["position"].try_clone().unwrap()).unwrap(),
        (0, 0)
    );
    assert_eq!(
        <(i32, i32)>::try_from(props["size"].try_clone().unwrap()).unwrap(),
        (64, 32)
    );
    assert_eq!(u32_of(&props["source_type"]), 1);
    assert_eq!(str_of(&props["mapping_id"]), "DP-1");
    assert_eq!(
        u64::try_from(&props["pipewire-serial"]).unwrap(),
        fakes::SERIAL
    );
    let (issuer, version, data) = restore_of(&results);
    assert_eq!((issuer.as_str(), version), ("hyperwm", 3));
    assert_eq!(str_of(&data["output"]), "DP-1");
    assert_eq!(str_of(&data["token"]), "todo");
    assert_eq!(u32_of(&data["withCursor"]), 2);
    assert!(u64::try_from(&data["timeIssued"]).unwrap() > 0);

    {
        let streams = env.streams();
        let (name, params, buffers) = &streams.created[0];
        assert!(
            name.starts_with("hyperwm-portal-streaming-")
                && name.len() == "hyperwm-portal-streaming-".len() + 6
        );
        assert_eq!(*buffers, (4, 2, 32));
        // No dmabuf feedback: one memfd param of the compositor's shm format.
        assert_eq!(params.len(), 1);
        assert_eq!(params[0].drm_format, compositor::XRGB8888);
        assert!(params[0].modifiers.is_empty());
        assert_eq!((params[0].width, params[0].height), (64, 32));
        // max_fps 120 clamps the 60000 mHz refresh (the refresh is in millihertz).
        assert_eq!(params[0].framerate, 120);
    }

    wait_until("three frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 3
    });
    {
        let streams = env.streams();
        for (i, frame) in streams.queued.iter().take(3).enumerate() {
            assert!(streams.buffers.iter().any(|(id, _, _)| *id == frame.buffer));
            assert_eq!(frame.memory, BufferMemory::MemFd);
            assert!(!frame.meta.corrupted);
            assert_eq!(frame.meta.seq, i as u64);
            assert_eq!(frame.meta.transform, 0);
            assert_eq!(frame.first_pixel >> 16, 0xff00 | compositor::SOURCE_OUTPUT);
            let n = (frame.first_pixel & 0xffff) as i64;
            // ready(0, n, 500): pts = n s + 500 ns.
            assert_eq!(frame.meta.pts, n * 1_000_000_000 + 500);
            assert!(!frame.meta.damage.is_empty());
        }
        assert_eq!(streams.queued[0].meta.damage[0].width, 64);
    }
    // cursor_mode 2 (embedded) captures with the cursor.
    assert!(
        env.compositor()
            .log
            .lock()
            .unwrap()
            .output_captures
            .iter()
            .all(|&c| c == 1)
    );

    // A second Start on an active session answers 2.
    assert_eq!(start(&env, 1).0, 2);

    close_session(&env, 1);
    wait_until("the stream's end", Duration::from_secs(5), || {
        env.streams().disconnected == 1
    });

    // The closed session is gone: a later Start on its handle is refused
    // (the "No session found" error) and shares nothing again.
    let reply = env.call_raw(
        SCREENCAST,
        "Start",
        &(
            path(&format!("{REQ}1u")),
            path(&format!("{SES}1")),
            "org.example.App",
            "",
            empty(),
        ),
    );
    assert!(reply.is_err(), "Start on a closed session: {reply:?}");
    assert_eq!(env.streams().created.len(), 1);
}

fn screencast_restore_tokens() {
    let Some(env) = Env::start(
        "restore",
        Setup {
            picker_select: "none",
            ..Default::default()
        },
    ) else {
        return;
    };

    // Version 3, an existing output: no picker, the token comes back.
    create_session(&env, 1);
    let mut v3: HashMap<String, Value<'static>> = HashMap::new();
    v3.insert("output".into(), Value::from("DP-1"));
    v3.insert("withCursor".into(), Value::U32(2));
    v3.insert("token".into(), Value::from("todo"));
    v3.insert("timeIssued".into(), Value::U64(1));
    let mut options = empty();
    options.insert("restore_data", restore_value(3, "hyperwm", Value::from(v3)));
    assert_eq!(select_sources(&env, 1, options).0, 0);
    assert!(
        env.picker_calls().is_empty(),
        "valid restore data does not prompt"
    );
    let (response, results) = start(&env, 1);
    assert_eq!(response, 0);
    let (_, _, data) = restore_of(&results);
    assert_eq!(str_of(&data["output"]), "DP-1");
    assert_eq!(u32_of(&data["withCursor"]), 2);
    assert!(
        env.compositor()
            .log
            .lock()
            .unwrap()
            .output_captures
            .contains(&1)
    );

    // Version 3 with a geometry: a region of the output.
    create_session(&env, 2);
    let mut geo: HashMap<String, Value<'static>> = HashMap::new();
    geo.insert("output".into(), Value::from("DP-1"));
    geo.insert("geometry".into(), Value::from((1u32, 2u32, 10u32, 8u32)));
    geo.insert("withCursor".into(), Value::U32(1));
    let mut options = empty();
    options.insert(
        "restore_data",
        restore_value(3, "hyperwm", Value::from(geo)),
    );
    assert_eq!(select_sources(&env, 2, options).0, 0);
    let (response, results) = start(&env, 2);
    assert_eq!(response, 0);
    assert_eq!(u32_of(&results["source_type"]), 4);
    let (_, _, data) = restore_of(&results);
    assert_eq!(
        <(u32, u32, u32, u32)>::try_from(data["geometry"].try_clone().unwrap()).unwrap(),
        (1, 2, 10, 8)
    );
    assert!(
        env.compositor()
            .log
            .lock()
            .unwrap()
            .region_captures
            .contains(&(0, 1, 2, 10, 8))
    );

    // Version 3 with a window class.
    create_session(&env, 3);
    let mut window: HashMap<String, Value<'static>> = HashMap::new();
    window.insert("windowClass".into(), Value::from("firefox"));
    window.insert("windowHandle".into(), Value::U64(12345));
    let mut options = empty();
    options.insert(
        "restore_data",
        restore_value(3, "hyperwm", Value::from(window)),
    );
    assert_eq!(select_sources(&env, 3, options).0, 0);
    let (response, results) = start(&env, 3);
    assert_eq!(response, 0);
    assert_eq!(u32_of(&results["source_type"]), 2);
    assert!(
        env.compositor()
            .log
            .lock()
            .unwrap()
            .window_captures
            .iter()
            .any(|&(_, i)| i == 1)
    );

    // Version 2 (susbt).
    create_session(&env, 4);
    let mut options = empty();
    options.insert(
        "restore_data",
        restore_value(
            2,
            "hyperwm",
            Value::from(("todo".to_owned(), 0u32, "DP-1".to_owned(), true, 5u64)),
        ),
    );
    assert_eq!(select_sources(&env, 4, options).0, 0);
    assert!(env.picker_calls().is_empty());

    // Another issuer, an unknown version or a missing output: the picker
    // runs (and cancels here).
    for (n, value) in [
        (
            5,
            restore_value(
                3,
                "kde",
                Value::from(HashMap::<String, Value<'static>>::new()),
            ),
        ),
        (
            6,
            restore_value(
                9,
                "hyperwm",
                Value::from(HashMap::<String, Value<'static>>::new()),
            ),
        ),
        (7, {
            let mut m: HashMap<String, Value<'static>> = HashMap::new();
            m.insert("output".into(), Value::from("HDMI-A-9"));
            restore_value(3, "hyperwm", Value::from(m))
        }),
    ] {
        create_session(&env, n);
        let mut options = empty();
        options.insert("restore_data", value);
        assert_eq!(select_sources(&env, n, options).0, 1);
    }
    assert_eq!(env.picker_calls().len(), 3);
}

fn screencast_window() {
    let Some(env) = Env::start(
        "window",
        Setup {
            picker_select: "window:first",
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    let (response, results) = start(&env, 1);
    assert_eq!(response, 0);
    assert_eq!(u32_of(&results["source_type"]), 2);
    assert!(!results.contains_key("restore_data"), "no r flag, no token");
    let (_, props) = stream_of(&results);
    assert!(!props.contains_key("mapping_id"));
    assert_eq!(
        <(i32, i32)>::try_from(props["size"].try_clone().unwrap()).unwrap(),
        (32, 16)
    );
    // Cursor hidden by default.
    assert_eq!(
        env.compositor().log.lock().unwrap().window_captures[0],
        (0, 0)
    );
    wait_until("window frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 2
    });
    let streams = env.streams();
    assert_eq!(
        streams.queued[0].first_pixel >> 16,
        0xff00 | compositor::SOURCE_WINDOW
    );
    // A window's framerate is the default 60.
    assert_eq!(streams.created[0].1[0].framerate, 60);
}

fn screencast_region() {
    let Some(env) = Env::start(
        "region",
        Setup {
            picker_select: "region:DP-1@1,2,10,8",
            picker_flags: "r",
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    let (response, results) = start(&env, 1);
    assert_eq!(response, 0);
    assert_eq!(u32_of(&results["source_type"]), 4);
    let (_, _, data) = restore_of(&results);
    assert_eq!(str_of(&data["output"]), "DP-1");
    assert_eq!(
        <(u32, u32, u32, u32)>::try_from(data["geometry"].try_clone().unwrap()).unwrap(),
        (1, 2, 10, 8)
    );
    assert_eq!(u32_of(&data["withCursor"]), 1);
    assert_eq!(
        env.compositor().log.lock().unwrap().region_captures[0],
        (0, 1, 2, 10, 8)
    );
    wait_until("region frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 2
    });
    assert_eq!(
        env.streams().queued[0].first_pixel >> 16,
        0xff00 | compositor::SOURCE_REGION
    );
}

/// A failed screencopy frame (here: its copy, as HyperWM answers when the
/// output's size changed between the `buffer` event and the copy) does not
/// freeze the stream: the portal drops the frame and asks for the next one.
fn screencast_failed_copies_retry() {
    let Some(env) = Env::start(
        "failcopies",
        Setup {
            picker_select: "screen:DP-1",
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    assert_eq!(start(&env, 1).0, 0);
    wait_until("the first frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 2
    });

    env.compositor().send(Command::FailCopies(3));
    wait_until("three failed copies", Duration::from_secs(10), || {
        env.compositor().log.lock().unwrap().failed_copies == 3
    });
    let queued = env.streams().queued.len();
    // Frames flow again after the failures (each failed one was retried).
    wait_until("frames after the failures", Duration::from_secs(10), || {
        env.streams().queued.len() >= queued + 3
    });
    let streams = env.streams();
    assert_eq!(streams.disconnected, 0);
    // Only copied frames reach PipeWire, none flagged corrupted.
    assert!(streams.queued.iter().all(|f| !f.meta.corrupted));
    assert!(
        streams
            .queued
            .iter()
            .all(|f| f.first_pixel >> 16 == 0xff00 | compositor::SOURCE_OUTPUT)
    );
}

/// Toplevel export frames that fail as soon as they are created (the
/// shared window is gone) are retried MAX_RETRIES (10) times in a row, then
/// the portal stops asking.
fn screencast_failed_captures_give_up() {
    let Some(env) = Env::start(
        "failcaptures",
        Setup {
            picker_select: "window:first",
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    assert_eq!(start(&env, 1).0, 0);
    wait_until("window frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 2
    });

    env.compositor().send(Command::FailCaptures(1000));
    // The first frame that fails after the last ready one and ten retries.
    wait_until("eleven failed frames", Duration::from_secs(10), || {
        env.compositor().log.lock().unwrap().failed_captures >= 11
    });
    let captures = env.compositor().log.lock().unwrap().window_captures.len();
    std::thread::sleep(Duration::from_millis(500));
    let log = env.compositor().log.lock().unwrap();
    assert_eq!(log.failed_captures, 11);
    assert_eq!(
        log.window_captures.len(),
        captures,
        "no frame after the retries"
    );
}

fn screencast_workspace() {
    let Some(env) = Env::start(
        "workspace",
        Setup {
            picker_select: "workspace:dev",
            picker_flags: "r",
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    let mut options = empty();
    options.insert("cursor_mode", Value::U32(2));
    assert_eq!(select_sources(&env, 1, options).0, 0);
    let (response, results) = start(&env, 1);
    assert_eq!(response, 0);
    assert_eq!(u32_of(&results["source_type"]), 4);
    let (_, props) = stream_of(&results);
    assert_eq!(
        <(i32, i32)>::try_from(props["size"].try_clone().unwrap()).unwrap(),
        (48, 24)
    );
    let (_, _, data) = restore_of(&results);
    assert_eq!(str_of(&data["workspace"]), "dev");
    {
        let log = env.compositor().log.lock().unwrap();
        assert_eq!(log.workspace_sources, ["dev"]);
        // paint_cursors with an embedded cursor.
        assert_eq!(log.icc_sessions, [1]);
    }
    {
        let streams = env.streams();
        let params = &streams.created[0].1;
        assert_eq!(params.len(), 1);
        assert_eq!(params[0].drm_format, compositor::XRGB8888);
        assert_eq!((params[0].width, params[0].height), (48, 24));
        // max_fps for workspaces.
        assert_eq!(params[0].framerate, 120);
    }
    wait_until("workspace frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 2
    });
    {
        let streams = env.streams();
        let frame = &streams.queued[0];
        assert_eq!(
            frame.first_pixel >> 16,
            0xff00 | compositor::SOURCE_WORKSPACE
        );
        let n = (frame.first_pixel & 0xffff) as i64;
        assert_eq!(frame.meta.pts, n * 1_000_000_000 + 125);
        assert_eq!(frame.meta.damage.len(), 1);
        assert_eq!(
            (frame.meta.damage[0].width, frame.meta.damage[0].height),
            (48, 24)
        );
    }

    // The compositor stops the capture: the session reports Closed.
    let closed = watch(&env.conn, SESSION, "Closed");
    env.compositor().send(Command::StopWorkspaceSession);
    let msg = closed
        .recv_timeout(Duration::from_secs(5))
        .expect("Session::Closed");
    assert_eq!(msg.header().path().unwrap().as_str(), format!("{SES}1"));
    wait_until("the stream's end", Duration::from_secs(5), || {
        env.streams().disconnected == 1
    });
}

fn screencast_cancelled_and_errors() {
    let Some(env) = Env::start(
        "cancel",
        Setup {
            picker_select: "none",
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    // Request.Close runs the request's destroy callback; the bus object is
    // kept (released, not destroyed), so a second Close answers too.
    for _ in 0..2 {
        env.conn
            .call_method(
                Some(BUS_NAME),
                format!("{REQ}1").as_str(),
                Some("org.freedesktop.impl.portal.Request"),
                "Close",
                &(),
            )
            .unwrap();
    }
    assert_eq!(
        select_sources(&env, 1, empty()).0,
        1,
        "a cancelled picker fails the selection"
    );
    assert_eq!(start(&env, 1).0, 2, "nothing to start");

    // Unknown sessions are errors.
    let err = env
        .call_raw(
            SCREENCAST,
            "SelectSources",
            &(
                path(&format!("{REQ}9")),
                path(&format!("{SES}9")),
                "org.example.App",
                empty(),
            ),
        )
        .unwrap_err();
    assert!(err.to_string().contains("No session found"), "{err}");
    assert!(
        env.call_raw(
            SCREENCAST,
            "Start",
            &(
                path(&format!("{REQ}9")),
                path(&format!("{SES}9")),
                "org.example.App",
                "",
                empty()
            ),
        )
        .is_err()
    );
    // A wrongly typed option is an error too (a type mismatch).
    let mut options = empty();
    options.insert("cursor_mode", Value::from("embedded"));
    assert!(
        env.call_raw(
            SCREENCAST,
            "SelectSources",
            &(
                path(&format!("{REQ}1x")),
                path(&format!("{SES}1")),
                "org.example.App",
                options
            ),
        )
        .is_err()
    );
}

fn screencast_picker_error_notifies() {
    let Some(env) = Env::start(
        "pickererror",
        Setup {
            picker_select: "error",
            ..Default::default()
        },
    ) else {
        return;
    };
    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 1);
    wait_until("the notification", Duration::from_secs(5), || {
        env.tool_calls().iter().any(|c| c.starts_with("hyperctl "))
    });
    let call = env
        .tool_calls()
        .into_iter()
        .find(|c| c.starts_with("hyperctl "))
        .unwrap();
    let args: Vec<&str> = call["hyperctl ".len()..].split('\u{1f}').collect();
    assert_eq!(
        args,
        [
            "notify",
            "3",
            "7000",
            "0",
            "[portal] Could not open the share picker."
        ]
    );
}

fn screencast_custom_picker() {
    let Some(env) = Env::start(
        "custompicker",
        Setup {
            picker_select: "screen:DP-1",
            custom_picker: true,
            config: "hyperde.config{ portal = { screencopy = { allow_token_by_default = true } } }\n",
            ..Default::default()
        },
    ) else {
        return;
    };
    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    let calls = env.picker_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["ARGS"], "--allow-token");
    assert_eq!(calls[0]["QT_QPA_PLATFORM"], "wayland");
}

fn screencast_dmabuf() {
    let Some(env) = Env::start(
        "dmabuf",
        Setup {
            picker_select: "screen:DP-1",
            features: Features {
                dmabuf: true,
                ..Default::default()
            },
            allocator: true,
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    assert_eq!(start(&env, 1).0, 0);
    {
        let streams = env.streams();
        let params = &streams.created[0].1;
        // The dmabuf param (feedback modifiers) first, then shm.
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].modifiers, compositor::DMABUF_MODIFIERS);
        assert!(!params[0].fixated);
        assert!(params[1].modifiers.is_empty());
    }
    wait_until("dmabuf frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 2
    });
    {
        let streams = env.streams();
        // The portal fixated the allocator's modifier: the first update
        // offers it alone first, then the enumeration again.
        let update = &streams.updates[0];
        assert!(update[0].fixated);
        assert_eq!(update[0].modifiers, [compositor::DMABUF_MODIFIERS[0]]);
        assert_eq!(update[1].modifiers, compositor::DMABUF_MODIFIERS);
        assert!(
            streams
                .buffers
                .iter()
                .all(|(_, m, planes)| *m == BufferMemory::DmaBuf && *planes == 1)
        );
        assert!(
            streams
                .queued
                .iter()
                .all(|f| f.memory == BufferMemory::DmaBuf)
        );
    }
    let log = env.compositor().log.lock().unwrap();
    assert!(!log.dmabuf_buffers.is_empty());
    assert_eq!(
        log.dmabuf_buffers[0],
        (
            64,
            32,
            compositor::XRGB8888,
            compositor::DMABUF_MODIFIERS[0]
        )
    );
}

/// One usable modifier is still left to the portal (a format
/// with one modifier): the portal probes an allocation and fixes the
/// modifier it got.
fn screencast_dmabuf_single_modifier() {
    let Some(env) = Env::start(
        "dmabufone",
        Setup {
            picker_select: "screen:DP-1",
            features: Features {
                dmabuf: true,
                single_modifier: true,
                ..Default::default()
            },
            allocator: true,
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    assert_eq!(start(&env, 1).0, 0);
    {
        let streams = env.streams();
        let params = &streams.created[0].1;
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].modifiers, [compositor::DMABUF_MODIFIERS[0]]);
        assert!(!params[0].fixated);
        assert!(params[0].video_format().dont_fixate);
    }
    wait_until("dmabuf frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 2
    });
    let streams = env.streams();
    let update = &streams.updates[0];
    assert!(update[0].fixated);
    assert!(!update[0].video_format().dont_fixate);
    assert_eq!(update[0].modifiers, [compositor::DMABUF_MODIFIERS[0]]);
    assert!(
        streams
            .queued
            .iter()
            .all(|f| f.memory == BufferMemory::DmaBuf)
    );
}

/// When the probe of the one modifier fails, the stream falls back to
/// shared memory (only shared memory is offered).
fn screencast_dmabuf_single_modifier_falls_back_to_shm() {
    let Some(env) = Env::start(
        "dmabufonefail",
        Setup {
            picker_select: "screen:DP-1",
            features: Features {
                dmabuf: true,
                single_modifier: true,
                ..Default::default()
            },
            allocator: true,
            allocator_fails: true,
            ..Default::default()
        },
    ) else {
        return;
    };

    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    assert_eq!(start(&env, 1).0, 0);
    wait_until("shm frames", Duration::from_secs(10), || {
        env.streams().queued.len() >= 2
    });
    let streams = env.streams();
    let update = &streams.updates[0];
    assert_eq!(update.len(), 1);
    assert!(update[0].modifiers.is_empty());
    assert!(
        streams
            .buffers
            .iter()
            .all(|(_, m, planes)| *m == BufferMemory::MemFd && *planes == 1)
    );
    assert!(
        streams
            .queued
            .iter()
            .all(|f| f.memory == BufferMemory::MemFd)
    );
    assert!(
        env.compositor()
            .log
            .lock()
            .unwrap()
            .dmabuf_buffers
            .is_empty()
    );
}

fn screencast_dmabuf_force_shm() {
    let Some(env) = Env::start(
        "forceshm",
        Setup {
            picker_select: "screen:DP-1",
            features: Features {
                dmabuf: true,
                ..Default::default()
            },
            allocator: true,
            config: "hyperde.config{ portal = { screencopy = { force_shm = true, max_fps = 30 } } }\n",
            ..Default::default()
        },
    ) else {
        return;
    };
    create_session(&env, 1);
    assert_eq!(select_sources(&env, 1, empty()).0, 0);
    assert_eq!(start(&env, 1).0, 0);
    let streams = env.streams();
    let params = &streams.created[0].1;
    assert_eq!(params.len(), 1);
    assert!(params[0].modifiers.is_empty());
    assert_eq!(params[0].framerate, 30);
}

fn screenshot_and_pick_color() {
    let Some(env) = Env::start(
        "screenshot",
        Setup {
            tools: &["grim", "slurp", "hyperwm-picker"],
            ..Default::default()
        },
    ) else {
        return;
    };

    assert_eq!(u32_of(&env.property(SCREENSHOT, "version")), 2);

    let req = path("/org/freedesktop/portal/desktop/request/1_1/shot");
    let (response, results) = env.call(
        SCREENSHOT,
        "Screenshot",
        &(&req, "org.example.App", "", empty()),
    );
    assert_eq!(response, 0);
    let uri = str_of(&results["uri"]);
    let runtime = env.dir.join("runtime").join("hyperwm");
    let prefix = format!("file://{}/hyperwm_screenshot_", runtime.display());
    assert!(uri.starts_with(&prefix) && uri.ends_with(".png"), "{uri}");
    let file = PathBuf::from(&uri["file://".len()..]);
    assert_eq!(std::fs::read(&file).unwrap(), b"\x89PNG fake");

    // Interactive: slurp's geometry goes to grim; the previous file goes.
    let mut options = empty();
    options.insert("interactive", Value::Bool(true));
    let (response, results) = env.call(
        SCREENSHOT,
        "Screenshot",
        &(&req, "org.example.App", "", options),
    );
    assert_eq!(response, 0);
    let second = PathBuf::from(&str_of(&results["uri"])["file://".len()..]);
    assert!(second.exists());
    if second != file {
        assert!(!file.exists(), "the last screenshot is removed");
    }
    let calls = env.tool_calls();
    assert!(calls.iter().any(|c| c == "slurp "));
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("grim -g\u{1f}1,2 30x20\u{1f}"))
    );

    // hyperwm-picker wins over slurp.
    let (response, results) = env.call(
        SCREENSHOT,
        "PickColor",
        &(&req, "org.example.App", "", empty()),
    );
    assert_eq!(response, 0);
    let color: (f64, f64, f64) =
        <(f64, f64, f64)>::try_from(results["color"].try_clone().unwrap()).unwrap();
    assert!((color.0 - 12.0 / 255.0).abs() < 1e-9);
    assert!((color.1 - 34.0 / 255.0).abs() < 1e-9);
    assert!((color.2 - 56.0 / 255.0).abs() < 1e-9);
    assert!(
        env.tool_calls()
            .iter()
            .any(|c| c == "hyperwm-picker --format=rgb\u{1f}--no-fancy")
    );
}

fn screenshot_with_slurp_only() {
    let Some(env) = Env::start(
        "slurpcolor",
        Setup {
            tools: &["grim", "slurp"],
            ..Default::default()
        },
    ) else {
        return;
    };
    let req = path("/org/freedesktop/portal/desktop/request/1_1/pick");
    let (response, results) = env.call(
        SCREENSHOT,
        "PickColor",
        &(&req, "org.example.App", "", empty()),
    );
    assert_eq!(response, 0);
    let color: (f64, f64, f64) =
        <(f64, f64, f64)>::try_from(results["color"].try_clone().unwrap()).unwrap();
    assert!((color.0 - 40.0 / 255.0).abs() < 1e-9);
    assert!((color.1 - 50.0 / 255.0).abs() < 1e-9);
    assert!((color.2 - 60.0 / 255.0).abs() < 1e-9);
    assert!(env.tool_calls().iter().any(|c| c == "slurp -p"));
}

fn screenshot_needs_grim() {
    let Some(env) = Env::start("nogrim", Setup::default()) else {
        return;
    };
    let req = path("/org/freedesktop/portal/desktop/request/1_1/shot");
    let err = env
        .call_raw(
            SCREENSHOT,
            "Screenshot",
            &(&req, "org.example.App", "", empty()),
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("Unknown") || err.to_string().contains("interface"),
        "{err}"
    );
}

fn global_shortcuts() {
    let Some(env) = Env::start("shortcuts", Setup::default()) else {
        return;
    };

    let mut copy_data: HashMap<&str, Value<'_>> = HashMap::new();
    copy_data.insert("description", Value::from("Copy"));
    copy_data.insert("preferred_trigger", Value::from("CTRL+C"));
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("shortcuts", Value::from(vec![("copy", copy_data)]));
    let (response, results) = env.call(
        SHORTCUTS,
        "CreateSession",
        &(
            path(&format!("{REQ}g1")),
            path(&format!("{SES}g1")),
            "org.example.App",
            options,
        ),
    );
    assert_eq!((response, results.len()), (0, 0));

    let mut paste: HashMap<&str, Value<'_>> = HashMap::new();
    paste.insert("description", Value::from("Paste"));
    let (response, results) = env.call(
        SHORTCUTS,
        "BindShortcuts",
        &(
            path(&format!("{REQ}g2")),
            path(&format!("{SES}g1")),
            vec![("paste", paste)],
            "org.example.App",
            empty(),
        ),
    );
    assert_eq!(response, 0);
    let bound: Vec<(String, Results)> =
        Vec::try_from(results["shortcuts"].try_clone().unwrap()).unwrap();
    assert_eq!(bound.len(), 1);
    assert_eq!(bound[0].0, "paste");
    assert_eq!(str_of(&bound[0].1["description"]), "Paste");
    assert_eq!(str_of(&bound[0].1["trigger_description"]), "");

    let (response, results) = env.call(
        SHORTCUTS,
        "ListShortcuts",
        &(path(&format!("{REQ}g3")), path(&format!("{SES}g1"))),
    );
    assert_eq!(response, 0);
    let listed: Vec<(String, Results)> =
        Vec::try_from(results["shortcuts"].try_clone().unwrap()).unwrap();
    let ids: Vec<&str> = listed.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["copy", "paste"]);

    wait_until("the registrations", Duration::from_secs(5), || {
        env.compositor().log.lock().unwrap().shortcuts.len() == 2
    });
    assert_eq!(
        env.compositor().log.lock().unwrap().shortcuts,
        [
            (
                "copy".to_owned(),
                "org.example.App".to_owned(),
                "Copy".to_owned(),
                String::new()
            ),
            (
                "paste".to_owned(),
                "org.example.App".to_owned(),
                "Paste".to_owned(),
                String::new()
            ),
        ]
    );

    // Unknown sessions answer 1.
    let (response, _) = env.call(
        SHORTCUTS,
        "ListShortcuts",
        &(path(&format!("{REQ}g4")), path(&format!("{SES}nope"))),
    );
    assert_eq!(response, 1);

    let activated = watch(&env.conn, SHORTCUTS, "Activated");
    let deactivated = watch(&env.conn, SHORTCUTS, "Deactivated");
    std::thread::sleep(Duration::from_millis(100));
    env.compositor().send(Command::PressShortcut(0));
    let msg = activated
        .recv_timeout(Duration::from_secs(5))
        .expect("Activated");
    let body = msg.body();
    let (session, id, time, opts): (ObjectPath<'_>, String, u64, Results) =
        body.deserialize().unwrap();
    assert_eq!(session.as_str(), format!("{SES}g1"));
    assert_eq!((id.as_str(), time, opts.len()), ("copy", 7, 0));
    env.compositor().send(Command::ReleaseShortcut(1));
    let msg = deactivated
        .recv_timeout(Duration::from_secs(5))
        .expect("Deactivated");
    let body = msg.body();
    let (_, id, time, _): (ObjectPath<'_>, String, u64, Results) = body.deserialize().unwrap();
    assert_eq!((id.as_str(), time), ("paste", 8));
}

fn input_capture() {
    let Some(env) = Env::start("inputcapture", Setup::default()) else {
        return;
    };

    assert_eq!(u32_of(&env.property(INPUT_CAPTURE, "version")), 1);
    assert_eq!(
        u32_of(&env.property(INPUT_CAPTURE, "SupportedCapabilities")),
        3
    );

    let session = format!("{SES}i1");
    let mut options = empty();
    options.insert("capabilities", Value::U32(1));
    let (response, results) = env.call(
        INPUT_CAPTURE,
        "CreateSession",
        &(
            path(&format!("{REQ}i1")),
            path(&session),
            "org.example.App",
            "",
            options,
        ),
    );
    assert_eq!(response, 0);
    assert_eq!(u32_of(&results["capabilities"]), 3);
    assert_eq!(str_of(&results["session_id"]), "input-capture-0");
    assert_eq!(
        env.compositor().log.lock().unwrap().ic_sessions,
        ["input-capture-0"]
    );

    let (response, results) = env.call(
        INPUT_CAPTURE,
        "GetZones",
        &(
            path(&format!("{REQ}i2")),
            path(&session),
            "org.example.App",
            empty(),
        ),
    );
    assert_eq!(response, 0);
    let zones: Vec<(u32, u32, i32, i32)> =
        Vec::try_from(results["zones"].try_clone().unwrap()).unwrap();
    assert_eq!(zones, [(64, 32, 0, 0)]);
    assert_eq!(u32_of(&results["zone_set"]), 1);

    let barrier = |id: u32, pos: (i32, i32, i32, i32)| {
        let mut b: HashMap<&str, Value<'static>> = HashMap::new();
        b.insert("barrier_id", Value::U32(id));
        b.insert("position", Value::from(pos));
        b
    };
    let (response, results) = env.call(
        INPUT_CAPTURE,
        "SetPointerBarriers",
        &(
            path(&format!("{REQ}i3")),
            path(&session),
            "org.example.App",
            empty(),
            vec![barrier(5, (0, 0, 0, 31)), barrier(6, (10, 0, 10, 31))],
            1u32,
        ),
    );
    assert_eq!(response, 0);
    let failed: Vec<u32> = Vec::try_from(results["failed_barriers"].try_clone().unwrap()).unwrap();
    assert_eq!(failed, [6]);

    // A stale zone set fails every barrier.
    let (_, results) = env.call(
        INPUT_CAPTURE,
        "SetPointerBarriers",
        &(
            path(&format!("{REQ}i4")),
            path(&session),
            "org.example.App",
            empty(),
            vec![barrier(7, (0, 0, 0, 31))],
            9u32,
        ),
    );
    let failed: Vec<u32> = Vec::try_from(results["failed_barriers"].try_clone().unwrap()).unwrap();
    assert_eq!(failed, [7]);

    assert_eq!(
        env.call(
            INPUT_CAPTURE,
            "Enable",
            &(path(&session), "org.example.App", empty())
        )
        .0,
        0
    );
    let mut release = empty();
    release.insert("activation_id", Value::U32(3));
    release.insert("cursor_position", Value::from((5.5f64, 6.25f64)));
    assert_eq!(
        env.call(
            INPUT_CAPTURE,
            "Release",
            &(path(&session), "org.example.App", release)
        )
        .0,
        0
    );
    // Release needs an activation id.
    assert_eq!(
        env.call(
            INPUT_CAPTURE,
            "Release",
            &(path(&session), "org.example.App", empty())
        )
        .0,
        1
    );
    assert_eq!(
        env.call(
            INPUT_CAPTURE,
            "Disable",
            &(path(&session), "org.example.App", empty())
        )
        .0,
        0
    );
    wait_until("the requests", Duration::from_secs(5), || {
        env.compositor().log.lock().unwrap().ic_requests.len() >= 5
    });
    assert_eq!(
        env.compositor().log.lock().unwrap().ic_requests,
        [
            "clear",
            "add 1 1 0 0 0 31",
            "enable",
            "release 3 5.5 6.25",
            "disable"
        ]
    );

    let reply = env
        .call_raw(
            INPUT_CAPTURE,
            "ConnectToEIS",
            &(path(&session), "org.example.App", empty()),
        )
        .unwrap();
    let fd: zbus::zvariant::OwnedFd = reply.body().deserialize().unwrap();
    let st = rustix::fs::fstat(&fd).unwrap();
    assert!(st.st_ino != 0);
    let err = env
        .call_raw(
            INPUT_CAPTURE,
            "ConnectToEIS",
            &(path(&format!("{SES}nope")), "org.example.App", empty()),
        )
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("org.freedesktop.portal.Error.Failed"),
        "{err}"
    );

    let activated = watch(&env.conn, INPUT_CAPTURE, "Activated");
    let deactivated = watch(&env.conn, INPUT_CAPTURE, "Deactivated");
    let disabled = watch(&env.conn, INPUT_CAPTURE, "Disabled");
    let zones_changed = watch(&env.conn, INPUT_CAPTURE, "ZonesChanged");
    std::thread::sleep(Duration::from_millis(100));

    env.compositor()
        .send(Command::InputActivate { x: 100.5, y: 20.25 });
    let msg = activated
        .recv_timeout(Duration::from_secs(5))
        .expect("Activated");
    let body = msg.body();
    let (p, results): (ObjectPath<'_>, Results) = body.deserialize().unwrap();
    assert_eq!(p.as_str(), session);
    assert_eq!(u32_of(&results["activation_id"]), 9);
    // The internal barrier id maps back to the client's.
    assert_eq!(u32_of(&results["barrier_id"]), 5);
    let pos: (f64, f64) =
        <(f64, f64)>::try_from(results["cursor_position"].try_clone().unwrap()).unwrap();
    assert_eq!(pos, (100.5, 20.25));

    env.compositor().send(Command::InputDeactivate(9));
    let msg = deactivated
        .recv_timeout(Duration::from_secs(5))
        .expect("Deactivated");
    let body = msg.body();
    let (_, results): (ObjectPath<'_>, Results) = body.deserialize().unwrap();
    assert_eq!(u32_of(&results["activation_id"]), 9);

    env.compositor().send(Command::InputDisable);
    disabled
        .recv_timeout(Duration::from_secs(5))
        .expect("Disabled");

    // An output's done changes the zone set; the signal carries the old one.
    env.compositor().send(Command::OutputDone);
    let msg = zones_changed
        .recv_timeout(Duration::from_secs(5))
        .expect("ZonesChanged");
    let body = msg.body();
    let (_, results): (ObjectPath<'_>, Results) = body.deserialize().unwrap();
    assert_eq!(u32_of(&results["zone_set"]), 1);
    let (_, results) = env.call(
        INPUT_CAPTURE,
        "GetZones",
        &(
            path(&format!("{REQ}i5")),
            path(&session),
            "org.example.App",
            empty(),
        ),
    );
    assert_eq!(u32_of(&results["zone_set"]), 2);

    // A closed session is dead.
    env.conn
        .call_method(
            Some(BUS_NAME),
            session.as_str(),
            Some(SESSION),
            "Close",
            &(),
        )
        .unwrap();
    wait_until("the disable on close", Duration::from_secs(5), || {
        env.compositor().log.lock().unwrap().ic_requests.len() >= 6
    });
    let (response, _) = env.call(
        INPUT_CAPTURE,
        "GetZones",
        &(
            path(&format!("{REQ}i6")),
            path(&session),
            "org.example.App",
            empty(),
        ),
    );
    assert_eq!(response, 1);
}

fn properties_and_names() {
    let Some(env) = Env::start("properties", Setup::default()) else {
        return;
    };
    assert_eq!(u32_of(&env.property(SCREENCAST, "version")), 6);
    assert_eq!(u32_of(&env.property(SCREENCAST, "AvailableSourceTypes")), 7);
    assert_eq!(u32_of(&env.property(SCREENCAST, "AvailableCursorModes")), 3);
    let dbus = zbus::blocking::fdo::DBusProxy::new(&env.conn).unwrap();
    assert!(dbus.name_has_owner(BUS_NAME.try_into().unwrap()).unwrap());
    // GlobalShortcuts registers no version property.
    let proxy = zbus::blocking::fdo::PropertiesProxy::builder(&env.conn)
        .destination(BUS_NAME)
        .unwrap()
        .path(OBJECT_PATH)
        .unwrap()
        .build()
        .unwrap();
    assert!(
        proxy
            .get(
                zbus::names::InterfaceName::try_from(SHORTCUTS).unwrap(),
                "version"
            )
            .is_err()
    );
}

fn dynamic_toplevel_bind() {
    let Some(env) = Env::start(
        "dynamicbind",
        Setup {
            picker_select: "none",
            config: "hyperde.config{ portal = { toplevel_dynamic_bind = true } }\n",
            ..Default::default()
        },
    ) else {
        return;
    };
    assert_eq!(env.compositor().log.lock().unwrap().toplevel_binds, 0);
    create_session(&env, 1);
    wait_until("the bind", Duration::from_secs(5), || {
        env.compositor().log.lock().unwrap().toplevel_binds == 1
    });
    close_session(&env, 1);
    create_session(&env, 2);
    wait_until("the second bind", Duration::from_secs(5), || {
        env.compositor().log.lock().unwrap().toplevel_binds == 2
    });
}

fn bus_loss_terminates() {
    let Some(mut env) = Env::start("busloss", Setup::default()) else {
        return;
    };
    env.bus.as_mut().unwrap().stop();
    let handle = env.portal.take().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !handle.is_finished() {
        assert!(Instant::now() < deadline, "the portal outlived its bus");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(handle.join().unwrap(), 0);
}

fn compositor_loss_terminates() {
    let Some(mut env) = Env::start("comploss", Setup::default()) else {
        return;
    };
    env.compositor.take();
    let handle = env.portal.take().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !handle.is_finished() {
        assert!(
            Instant::now() < deadline,
            "the portal outlived its compositor"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(handle.join().unwrap(), 0);
}

fn startup_without_bus_fails() {
    let dir = case_dir("nobus");
    let (_compositor, fd) = FakeCompositor::start(Features::default());
    let streams: SharedLog = Arc::default();
    let setup = Setup::default();
    let missing = format!("unix:path={}", dir.join("no-such-bus").display());
    let options = options_for(&dir, &setup, &missing, fd, streams);
    let code = std::thread::spawn(move || hyperwm_portal::run(options))
        .join()
        .unwrap();
    assert_eq!(code, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

fn screencopy_needs_its_protocol() {
    let Some(env) = Env::start(
        "noscreencopy",
        Setup {
            features: Features {
                no_screencopy: true,
                ..Default::default()
            },
            ..Default::default()
        },
    ) else {
        return;
    };
    assert!(
        env.call_raw(
            SCREENCAST,
            "CreateSession",
            &(
                path(&format!("{REQ}1")),
                path(&format!("{SES}1")),
                "org.example.App",
                empty()
            ),
        )
        .is_err()
    );
}

fn main() {
    if let Some(code) = roles::dispatch() {
        std::process::exit(code);
    }

    if std::env::var_os("HYPERWM_PORTAL_TEST_LOG").is_none() {
        hyperwm_portal::helpers::log::set_quiet(true);
    } else {
        hyperwm_portal::helpers::log::set_verbose(true);
    }

    let cases: &[(&str, fn())] = &[
        (
            "screencast_output_with_picker",
            screencast_output_with_picker,
        ),
        ("screencast_restore_tokens", screencast_restore_tokens),
        ("screencast_window", screencast_window),
        ("screencast_region", screencast_region),
        (
            "screencast_failed_copies_retry",
            screencast_failed_copies_retry,
        ),
        (
            "screencast_failed_captures_give_up",
            screencast_failed_captures_give_up,
        ),
        ("screencast_workspace", screencast_workspace),
        (
            "screencast_cancelled_and_errors",
            screencast_cancelled_and_errors,
        ),
        (
            "screencast_picker_error_notifies",
            screencast_picker_error_notifies,
        ),
        ("screencast_custom_picker", screencast_custom_picker),
        ("screencast_dmabuf", screencast_dmabuf),
        (
            "screencast_dmabuf_single_modifier",
            screencast_dmabuf_single_modifier,
        ),
        (
            "screencast_dmabuf_single_modifier_falls_back_to_shm",
            screencast_dmabuf_single_modifier_falls_back_to_shm,
        ),
        ("screencast_dmabuf_force_shm", screencast_dmabuf_force_shm),
        ("screenshot_and_pick_color", screenshot_and_pick_color),
        ("screenshot_with_slurp_only", screenshot_with_slurp_only),
        ("screenshot_needs_grim", screenshot_needs_grim),
        ("global_shortcuts", global_shortcuts),
        ("input_capture", input_capture),
        ("properties_and_names", properties_and_names),
        ("dynamic_toplevel_bind", dynamic_toplevel_bind),
        ("bus_loss_terminates", bus_loss_terminates),
        ("compositor_loss_terminates", compositor_loss_terminates),
        ("startup_without_bus_fails", startup_without_bus_fails),
        (
            "screencopy_needs_its_protocol",
            screencopy_needs_its_protocol,
        ),
    ];

    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    let mut failed = Vec::new();
    let mut ran = 0;
    for (name, case) in cases {
        if !filters.is_empty() && !filters.iter().any(|f| name.contains(f.as_str())) {
            continue;
        }
        ran += 1;
        println!("test {name} ...");
        match std::panic::catch_unwind(case) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed.push(*name);
            }
        }
    }
    println!(
        "\ntest result: {}. {} passed; {} failed",
        if failed.is_empty() { "ok" } else { "FAILED" },
        ran - failed.len(),
        failed.len()
    );
    if !failed.is_empty() {
        println!("failures: {failed:?}");
        std::process::exit(1);
    }
}
