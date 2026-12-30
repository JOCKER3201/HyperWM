// HyperWM test: the Xwayland server's lifecycle of src/xwayland/server.rs
// with the real /usr/bin/Xwayland against the in-process compositor of the
// window tests: the display number, the lock file and the two -listenfd
// sockets under a private directory, -displayfd readiness, the window
// manager on the -wm socket, an X client's window reaching the window
// manager, and the restart after Xwayland's death with DISPLAY exported
// again.
//
// Isolation: the sockets and the lock file are in a private directory under
// CARGO_TARGET_TMPDIR (the server's environment), never /tmp/.X11-unix;
// Xwayland runs through tests/xwayland_support/hyperwm_test_xwayland.rs in a
// private user and mount namespace whose /tmp is a private directory (it
// writes its compiled keymap to /tmp), with -shm so that it never looks for
// a GPU, and with private HOME, XDG_RUNTIME_DIR and TMPDIR. It is a Wayland
// client of the in-process display over WAYLAND_SOCKET only. The only
// process signalled is the Xwayland this test started, by its pid. The
// process environment (DISPLAY) is changed, so the tests of this target
// take a lock.

mod window_support;

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::window::window_backend::BackendType;
use hyperwm_compositor::managers::xwayland_manager::{G_XWAYLAND_MANAGER, XWaylandManager};
use hyperwm_compositor::protocols::core::data_device::{PROTO_DATA, WlDataDeviceProtocol};
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_compositor::protocols::core::shm::{PROTO_SHM, WlShmProtocol};
use hyperwm_compositor::protocols::core::subcompositor::{
    PROTO_SUBCOMPOSITOR, WlSubcompositorProtocol,
};
use hyperwm_compositor::protocols::xwayland_shell::{PROTO_XWAYLAND_SHELL, XWaylandShellProtocol};
use hyperwm_compositor::xwayland::server::{XWaylandEnvironment, set_environment};
use hyperwm_compositor::xwayland::xwayland::{G_XWAYLAND, XWayland};
use hyperwm_utils::memory::{make_unique, make_unique_cyclic};
use hyperwm_x11::x11rb::connection::Connection;
use hyperwm_x11::x11rb::protocol::xproto::{self, ConnectionExt};
use hyperwm_x11::x11rb::rust_connection::{DefaultStream, RustConnection};
use hyperwm_x11::x11rb::wrapper::ConnectionExt as _;
use window_support::Desktop;

const XWAYLAND: &str = "/usr/bin/Xwayland";

/// The tests change the process environment (DISPLAY).
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A private directory of this test.
fn test_dir(tag: &str) -> (PathBuf, Dirs) {
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("xwl-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("test directory");
    let dirs = Dirs { root: root.clone() };
    (root, dirs)
}

/// The server's environment on `root` with the stand-in binary (never
/// started by the tests that do not dispatch the display).
fn environment_in(root: &Path) -> XWaylandEnvironment {
    XWaylandEnvironment {
        socket_dir: root.join("x"),
        lock_dir: root.to_path_buf(),
        binary: env!("CARGO_BIN_EXE_hyperwm-test-xwayland").to_string(),
        ..Default::default()
    }
}

/// Runs the display until `done` holds; false after `timeout`.
fn pump_until(desktop: &Desktop, timeout: Duration, done: impl Fn() -> bool) -> bool {
    let display = desktop.event_loop.display.clone();
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        // waits for the X socket, the displayfd pipe and Xwayland's requests
        display.get_event_loop().dispatch(20).expect("dispatch");
        display.flush_clients();
    }
    done()
}

/// Waits for `pid` to exit (it is this test's child); kills it after
/// `timeout`. Returns its exit code if it exited normally.
fn reap(pid: i32, timeout: Duration) -> Option<i32> {
    let p = rustix::process::Pid::from_raw(pid)?;
    let deadline = Instant::now() + timeout;
    loop {
        match rustix::process::waitpid(Some(p), rustix::process::WaitOptions::NOHANG) {
            Ok(Some((_, status))) => return status.exit_status(),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
            let _ = rustix::process::waitpid(Some(p), rustix::process::WaitOptions::empty());
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Dirs {
    root: PathBuf,
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn display_numbers_skip_live_locks_and_reuse_stale_ones() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, _dirs) = test_dir("locks");
    set_environment(environment_in(&root));
    // display 0 is locked by a live process (this one), display 1 by a pid
    // that cannot exist (kill(2) answers ESRCH above pid_max)
    std::fs::write(
        root.join(".X0-lock"),
        format!("{:010}\n", std::process::id()),
    )
    .expect("lock 0");
    std::fs::write(root.join(".X1-lock"), "2147483647\n").expect("lock 1");

    let desktop = Desktop::new(&[]);
    G_XWAYLAND.set(make_unique(XWayland::new(true)));
    assert!(G_XWAYLAND.pin().enabled());
    assert_eq!(G_XWAYLAND.pin().server.get().display(), 1);
    assert_eq!(std::env::var("DISPLAY").as_deref(), Ok(":1"));
    assert_eq!(
        std::fs::read_to_string(root.join(".X1-lock")).expect("lock"),
        format!("{:010}\n", std::process::id())
    );
    // the live lock is left alone
    assert!(root.join(".X0-lock").exists());

    // the server is never started here: its destructor removes its files
    G_XWAYLAND.reset();
    assert!(!root.join(".X1-lock").exists());
    assert!(!root.join("x").join("X1").exists());
    assert!(!root.join("x").join("X1_").exists());
    drop(desktop);
}

#[test]
fn an_abstract_socket_replaces_the_underscore_socket() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, _dirs) = test_dir("abstract");
    set_environment(environment_in(&root));

    let desktop = Desktop::new(&[(
        "xwayland:create_abstract_socket",
        hyperwm_compositor::config::config_value::ConfigData::Int(1),
    )]);
    G_XWAYLAND.set(make_unique(XWayland::new(true)));
    assert_eq!(G_XWAYLAND.pin().server.get().display(), 0);
    let socket_dir = root.join("x");
    // socket 0 is abstract with socket 1's path as its name; socket 1 stays a file
    assert!(socket_dir.join("X0").exists());
    assert!(!socket_dir.join("X0_").exists());
    {
        use std::os::linux::net::SocketAddrExt;
        let name = socket_dir.join("X0");
        let addr =
            std::os::unix::net::SocketAddr::from_abstract_name(name.as_os_str().as_encoded_bytes())
                .expect("abstract address");
        UnixStream::connect_addr(&addr).expect("the abstract socket listens");
    }
    G_XWAYLAND.reset();
    drop(desktop);
}

#[test]
fn a_socket_directory_writable_by_others_is_refused() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use std::os::unix::fs::PermissionsExt;
    let (root, _dirs) = test_dir("perms");
    set_environment(environment_in(&root));
    std::fs::create_dir_all(root.join("x")).expect("socket dir");
    std::fs::set_permissions(root.join("x"), std::fs::Permissions::from_mode(0o777))
        .expect("chmod");

    let desktop = Desktop::new(&[]);
    G_XWAYLAND.set(make_unique(XWayland::new(true)));
    // check_permissions_for_socket_dir: no sticky bit and writable by others
    assert!(!G_XWAYLAND.pin().enabled());
    for i in 0..=32 {
        assert!(!root.join(format!(".X{i}-lock")).exists());
    }
    G_XWAYLAND.reset();

    // with the sticky bit it is accepted
    std::fs::set_permissions(root.join("x"), std::fs::Permissions::from_mode(0o1777))
        .expect("chmod");
    G_XWAYLAND.set(make_unique(XWayland::new(true)));
    assert!(G_XWAYLAND.pin().enabled());
    G_XWAYLAND.reset();
    drop(desktop);
}

#[test]
fn xwayland_disabled_closes_x_windows_and_unsets_display() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, _dirs) = test_dir("disabled");
    set_environment(environment_in(&root));
    let desktop = Desktop::new(&[]);
    // SAFETY: the tests of this target hold ENV_LOCK while they touch the environment.
    unsafe { std::env::set_var("DISPLAY", ":42") };
    G_XWAYLAND.set(make_unique(XWayland::new(false)));
    assert!(!G_XWAYLAND.pin().enabled());
    assert!(!G_XWAYLAND.pin().server.valid());
    assert!(std::env::var_os("DISPLAY").is_none());
    G_XWAYLAND.reset();

    // no binary: not started, nothing created
    let mut env = environment_in(&root);
    env.binary = root.join("missing").display().to_string();
    set_environment(env);
    G_XWAYLAND.set(make_unique(XWayland::new(true)));
    assert!(!G_XWAYLAND.pin().enabled());
    assert!(!root.join(".X0-lock").exists());
    G_XWAYLAND.reset();
    drop(desktop);
}

#[test]
fn xwayland_starts_serves_x_clients_and_restarts_after_its_death() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !Path::new(XWAYLAND).is_file() {
        eprintln!("skipped: {XWAYLAND} is not installed");
        return;
    }

    // short paths: the socket path must fit sockaddr_un
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("xwl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dirs = Dirs { root: root.clone() };
    for d in ["tmp", "home", "run"] {
        std::fs::create_dir_all(root.join(d)).expect("test directory");
    }
    let socket_dir = root.join("x");
    set_environment(XWaylandEnvironment {
        socket_dir: socket_dir.clone(),
        lock_dir: root.clone(),
        binary: env!("CARGO_BIN_EXE_hyperwm-test-xwayland").to_string(),
        extra_args: vec!["-shm".to_string()],
        child_env: vec![
            (
                "HYPERWM_TEST_XWAYLAND_TMP".to_string(),
                root.join("tmp").display().to_string(),
            ),
            (
                "HYPERWM_TEST_XWAYLAND_BINARY".to_string(),
                XWAYLAND.to_string(),
            ),
            ("HOME".to_string(), root.join("home").display().to_string()),
            (
                "XDG_RUNTIME_DIR".to_string(),
                root.join("run").display().to_string(),
            ),
            ("TMPDIR".to_string(), root.join("tmp").display().to_string()),
        ],
    });

    let desktop = Desktop::new(&[]);
    PROTO_SHM.set(make_unique_cyclic(|this| {
        WlShmProtocol::new(
            this,
            &hyperwm_protocols::wayland::WL_SHM_INTERFACE,
            2,
            "WLSHM",
        )
    }));
    PROTO_SUBCOMPOSITOR.set(make_unique_cyclic(|this| {
        WlSubcompositorProtocol::new(
            this,
            &hyperwm_protocols::wayland::WL_SUBCOMPOSITOR_INTERFACE,
            1,
            "WLSubcompositor",
        )
    }));
    PROTO_SEAT.set(make_unique_cyclic(|this| {
        WlSeatProtocol::new(
            this,
            &hyperwm_protocols::wayland::WL_SEAT_INTERFACE,
            9,
            "WLSeat",
        )
    }));
    PROTO_DATA.set(make_unique_cyclic(|this| {
        WlDataDeviceProtocol::new(
            this,
            &hyperwm_protocols::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
            3,
            "WLDataDevice",
        )
    }));
    PROTO_XWAYLAND_SHELL.set(make_unique_cyclic(|this| {
        XWaylandShellProtocol::new(
            this,
            &hyperwm_protocols::xwayland_shell_v1::XWAYLAND_SHELL_V1_INTERFACE,
            1,
            "XWaylandShell",
        )
    }));
    G_XWAYLAND_MANAGER.set(make_unique(XWaylandManager::new()));

    // create(): the first free display of the private lock directory
    G_XWAYLAND.set(make_unique(XWayland::new(true)));
    assert!(G_XWAYLAND.pin().enabled());
    let server = G_XWAYLAND.pin().server.get();
    assert_eq!(server.display(), 0);
    assert_eq!(server.display_name(), ":0");
    assert_eq!(std::env::var("DISPLAY").as_deref(), Ok(":0"));
    // the lock file: the pid as "{:010d}\n"
    let lock = std::fs::read_to_string(root.join(".X0-lock")).expect("lock file");
    assert_eq!(lock, format!("{:010}\n", std::process::id()));
    // xwayland:create_abstract_socket false: X0_ and X0 on the filesystem
    assert!(socket_dir.join("X0").exists());
    assert!(socket_dir.join("X0_").exists());
    drop(server);

    // start() from the idle callback, then the -displayfd handshake
    let ready = pump_until(&desktop, Duration::from_secs(30), || {
        let x = G_XWAYLAND.pin();
        x.wm.valid() || !x.server.valid()
    });
    let first_pid = G_XWAYLAND
        .pin()
        .server
        .get()
        .try_deref()
        .map_or(0, |s| s.pid());
    if !G_XWAYLAND.pin().wm.valid() {
        let code = reap(first_pid, Duration::from_secs(5));
        G_XWAYLAND.reset();
        if code == Some(77) {
            eprintln!(
                "skipped: no unprivileged user and mount namespaces to isolate Xwayland's /tmp"
            );
            return;
        }
        panic!("Xwayland did not become ready (ready: {ready}, exit code {code:?})");
    }
    assert!(first_pid > 0);
    // the stand-in disabled core dumps before the exec, and -core cannot
    // raise them again (Xwayland aborts at the teardown below)
    let limits = std::fs::read_to_string(format!("/proc/{first_pid}/limits"))
        .expect("limits of our Xwayland");
    let core = limits
        .lines()
        .find(|l| l.starts_with("Max core file size"))
        .expect("core limit line");
    let values: Vec<&str> = core["Max core file size".len()..]
        .split_whitespace()
        .collect();
    assert_eq!(&values[..2], ["0", "0"], "{core}");

    // an X client on the private socket
    let stream = UnixStream::connect(socket_dir.join("X0")).expect("connect to Xwayland");
    let (stream, _) = DefaultStream::from_unix_stream(stream).expect("stream");
    let x = RustConnection::connect_to_stream(stream, 0).expect("X setup");
    let x_root = x.setup().roots[0].root;

    // the window manager advertises itself
    let check_atom = x
        .intern_atom(false, b"_NET_SUPPORTING_WM_CHECK")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let name_atom = x
        .intern_atom(false, b"_NET_WM_NAME")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let wm_window = loop {
        let reply = x
            .get_property(false, x_root, check_atom, xproto::AtomEnum::WINDOW, 0, 1)
            .unwrap()
            .reply()
            .unwrap();
        if let Some(w) = reply.value32().and_then(|mut v| v.next()) {
            break w;
        }
        pump_until(&desktop, Duration::from_millis(100), || false);
    };
    let name = x
        .get_property(false, wm_window, name_atom, xproto::AtomEnum::ANY, 0, 64)
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(name.value, b"HyperWM");

    // a window with WM_CLASS reaches the window manager and its surface
    let window = x.generate_id().unwrap();
    x.create_window(
        x11rb_copy_from_parent(),
        window,
        x_root,
        0,
        0,
        200,
        150,
        0,
        xproto::WindowClass::INPUT_OUTPUT,
        0,
        &xproto::CreateWindowAux::new().background_pixel(0x0033_6699),
    )
    .unwrap();
    x.change_property8(
        xproto::PropMode::REPLACE,
        window,
        xproto::AtomEnum::WM_CLASS,
        xproto::AtomEnum::STRING,
        b"xclient\0XClient\0",
    )
    .unwrap();
    x.map_window(window).unwrap();
    x.flush().unwrap();

    let associated = pump_until(&desktop, Duration::from_secs(20), || {
        let x = G_XWAYLAND.pin();
        let Some(wm) = x.wm.try_pin() else {
            return false;
        };
        let surf = wm.window_for_xid(window);
        surf.valid() && surf.surface.valid() && surf.state.borrow().appid == "XClient"
    });
    assert!(
        associated,
        "the X window did not reach the window manager with its wl_surface"
    );
    let has_window = window_state().windows().iter().any(|w| {
        w.backend().client_id().type_ == BackendType::X11
            && w.backend().client_id().id == u64::from(window)
    });
    assert!(has_window);
    drop(x);

    // Xwayland dies: the WM socket hangs up, a new XWayland starts and
    // exports its DISPLAY again
    let before = G_XWAYLAND.addr();
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(first_pid).expect("pid"),
        rustix::process::Signal::KILL,
    )
    .expect("kill our Xwayland");
    let restarted = pump_until(&desktop, Duration::from_secs(30), || {
        G_XWAYLAND.addr() != before && G_XWAYLAND.pin().wm.valid()
    });
    reap(first_pid, Duration::from_secs(5));
    assert!(restarted, "Xwayland was not restarted");
    let second = G_XWAYLAND.pin().server.get();
    let second_pid = second.pid();
    assert_ne!(second_pid, first_pid);
    assert_eq!(std::env::var("DISPLAY").ok(), Some(second.display_name()));
    let display = second.display();
    drop(second);
    // the old window's X11 window is gone with the old window manager
    assert!(!window_state().windows().iter().any(|w| w.backend().valid()
        && w.backend().client_id().type_ == BackendType::X11
        && w.backend().client_id().id == u64::from(window)));

    // teardown: the lock file and the sockets go with the server. Without
    // the window manager Xwayland has no client left and resets; its second
    // screen initialisation finds no Wayland display (WAYLAND_SOCKET was
    // consumed) and it aborts with "Couldn't add screen", as it does after
    // the compositor's teardown; the stand-in keeps that from writing a core file
    G_XWAYLAND.reset();
    assert!(!root.join(format!(".X{display}-lock")).exists());
    assert!(!socket_dir.join(format!("X{display}")).exists());
    assert!(!socket_dir.join(format!("X{display}_")).exists());
    G_XWAYLAND_MANAGER.reset();
    assert!(std::env::var_os("DISPLAY").is_none());
    PROTO_XWAYLAND_SHELL.reset();
    PROTO_DATA.reset();
    PROTO_SEAT.reset();
    PROTO_SUBCOMPOSITOR.reset();
    PROTO_SHM.reset();
    drop(desktop);
    reap(second_pid, Duration::from_secs(10));
    // no core file in the test's working directory (the crate's directory)
    for pid in [first_pid, second_pid] {
        let core = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("core.{pid}"));
        assert!(!core.exists(), "{} was written", core.display());
    }
    drop(dirs);
}

fn x11rb_copy_from_parent() -> u8 {
    hyperwm_x11::x11rb::COPY_DEPTH_FROM_PARENT
}
