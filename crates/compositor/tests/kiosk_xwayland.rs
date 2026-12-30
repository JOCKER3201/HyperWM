// HyperWM's own test of the window rule effect `kiosk <output>` for an X11
// window (docs/KIOSK.md sections 2 and 4), against a
// real Xwayland: the X11 program is no client of the kiosk output's socket,
// so the rule names its output. The window the rule matches is the kiosk
// window (fullscreen on the kiosk output's hidden workspace, which X11
// clients see after the desktop's outputs in the Xwayland layout); a second
// ordinary window of the same class is treated as a dialog (shown on the
// desktop, floating); a window of another class stays on the desktop.
//
// Expected values are the sentences of docs/KIOSK.md and the Xwayland layout
// of `MonitorPositionController::arrange` (a packed row of the outputs):
// the desktop has two outputs (the second below the first in the Wayland
// layout), so the kiosk output's place is x = 3840 in Xwayland's and
// x = 1920 in the Wayland layout, and the X window's geometry shows which
// of the two the compositor used.
//
// Isolation: as tests/xwayland_server.rs: Xwayland runs through
// tests/xwayland_support/hyperwm_test_xwayland.rs in a private user and mount
// namespace whose /tmp is a private directory, with -shm, and with private
// HOME, XDG_RUNTIME_DIR and TMPDIR; its sockets and lock file are under
// CARGO_TARGET_TMPDIR; it is a client of the in-process display over
// WAYLAND_SOCKET only; the only process signalled is the Xwayland this test
// started. The test skips when /usr/bin/Xwayland or the namespaces are
// missing. The surfaces get a stand-in texture on every commit (there is no
// renderer here), as in the other tests of the kiosk outputs.
//
// Owner (fleet Picture and tools): unit kiosk.

mod kiosk_support;

use std::cell::RefCell;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::rule::engine::rule_engine;
use hyperwm_compositor::desktop::rule::rule::{IRule, RULE_PROP_CLASS};
use hyperwm_compositor::desktop::rule::window_rule::window_rule::WindowRule;
use hyperwm_compositor::desktop::rule::window_rule::window_rule_effect_container::WINDOW_RULE_EFFECT_KIOSK;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::window::window_backend::BackendType;
use hyperwm_compositor::kiosk::kiosk_manager::{is_kiosk_secondary, is_kiosk_window};
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use hyperwm_compositor::managers::xwayland_manager::{G_XWAYLAND_MANAGER, XWaylandManager};
use hyperwm_compositor::protocols::core::compositor::PROTO_COMPOSITOR;
use hyperwm_compositor::xwayland::server::{XWaylandEnvironment, set_environment};
use hyperwm_compositor::xwayland::xwayland::{G_XWAYLAND, XWayland};
use hyperwm_utils::memory::{make_shared, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_x11::x11rb::connection::Connection;
use hyperwm_x11::x11rb::protocol::xproto::{self, ConnectionExt};
use hyperwm_x11::x11rb::rust_connection::{DefaultStream, RustConnection};
use hyperwm_x11::x11rb::wrapper::ConnectionExt as _;
use kiosk_support::*;

const XWAYLAND: &str = "/usr/bin/Xwayland";

/// The class the window rule names (WM_CLASS is "instance\0class\0").
const KIOSK_CLASS: &str = "KioskStats";

/// The test starts Xwayland and changes the process environment (DISPLAY).
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Stops the Xwayland the test started and removes its directory, also when
/// an assertion failed.
struct Teardown {
    root: std::path::PathBuf,
}

impl Drop for Teardown {
    fn drop(&mut self) {
        let pid = G_XWAYLAND
            .try_pin()
            .and_then(|x| x.server.get().try_deref().map(|s| s.pid()));
        G_XWAYLAND.reset();
        G_XWAYLAND_MANAGER.reset();
        if let Some(pid) = pid.and_then(rustix::process::Pid::from_raw) {
            // Xwayland exits once its Wayland client is gone; ours only after a timeout
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                match rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::NOHANG) {
                    Ok(None) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Ok(None) => {
                        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                        let _ = rustix::process::waitpid(
                            Some(pid),
                            rustix::process::WaitOptions::empty(),
                        );
                        break;
                    }
                    _ => break,
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// An X window of `class` on the connection `x`, mapped.
fn x_window(x: &RustConnection, root: u32, class: &str, size: (u16, u16)) -> u32 {
    let window = x.generate_id().expect("an id");
    x.create_window(
        hyperwm_x11::x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        root,
        0,
        0,
        size.0,
        size.1,
        0,
        xproto::WindowClass::INPUT_OUTPUT,
        0,
        &xproto::CreateWindowAux::new().background_pixel(0x0033_6699),
    )
    .expect("create_window");
    x.change_property8(
        xproto::PropMode::REPLACE,
        window,
        xproto::AtomEnum::WM_CLASS,
        xproto::AtomEnum::STRING,
        format!("{class}\0{class}\0").as_bytes(),
    )
    .expect("WM_CLASS");
    x.map_window(window).expect("map_window");
    x.flush().expect("flush");
    window
}

/// The compositor's window of the X window `xid`, once it maps.
fn window_of(w: &World, xid: u32) -> WindowSp {
    let found = |wd: &WindowSp| {
        wd.mapped()
            && wd.backend().valid()
            && wd.backend().client_id().type_ == BackendType::X11
            && wd.backend().client_id().id == u64::from(xid)
    };
    assert!(
        w.run_until(20_000, || window_state().windows().iter().any(found)),
        "the X window {xid:#x} did not map"
    );
    window_state()
        .windows()
        .into_iter()
        .find(found)
        .expect("the window")
}

#[test]
fn the_window_rule_effect_kiosk_takes_an_x11_window_to_the_output() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !Path::new(XWAYLAND).is_file() {
        eprintln!("skipped: {XWAYLAND} is not installed");
        return;
    }

    // Xwayland runs with -core and aborts when the compositor's connection closes at the end: no core file of it
    // (the limit is inherited), none in the working directory
    rustix::process::setrlimit(
        rustix::process::Resource::Core,
        rustix::process::Rlimit {
            current: Some(0),
            maximum: Some(0),
        },
    )
    .expect("RLIMIT_CORE");

    // short paths: the socket path must fit sockaddr_un
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("kxw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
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
    // the desktop's two outputs (the second below the first) and the kiosk output
    let w = World::new("kiosk-xwayland");
    // declared after the world, so that it is dropped before it (the window manager's destructor reads options)
    let _teardown = Teardown { root: root.clone() };
    w.add_rule(MonitorRule {
        offset: v(0.0, 0.0),
        ..rule("HEADLESS-1")
    });
    w.add_rule(MonitorRule {
        offset: v(0.0, 1080.0),
        ..rule("HEADLESS-3")
    });
    w.add_rule(kiosk_rule("HEADLESS-2"));
    let desktop = w.monitor("HEADLESS-1");
    let _second = w.monitor("HEADLESS-3");
    let kiosk = w.monitor("HEADLESS-2");
    assert_eq!(kiosk.position.get(), v(1920.0, 0.0));
    assert_eq!(
        kiosk.xwayland_position.get(),
        v(3840.0, 0.0),
        "after the desktop's two outputs in Xwayland's row"
    );

    // the rule: the window whose class is KIOSK_CLASS goes to the kiosk output
    let window_rule = make_shared(WindowRule::new("kiosk-x11"));
    window_rule.register_match(RULE_PROP_CLASS, KIOSK_CLASS);
    window_rule
        .add_effect(WINDOW_RULE_EFFECT_KIOSK, "HEADLESS-2")
        .expect("the effect");
    rule_engine().register_rule(upcast!(window_rule.clone(), dyn IRule));

    // no renderer: every commit of Xwayland's surfaces gets a stand-in texture, so that they count as having a buffer
    let listeners: Rc<RefCell<Vec<ListenerHandle>>> = Rc::default();
    let keep = listeners.clone();
    let _new_surfaces = PROTO_COMPOSITOR
        .pin()
        .events
        .new_surface
        .listen(move |surface| {
            let weak = surface.downgrade();
            keep.borrow_mut()
                .push(surface.events.commit.listen(move |_| {
                    if let Some(surface) = weak.try_pin() {
                        surface.current.borrow_mut().texture = fake_texture();
                    }
                }));
        });

    G_XWAYLAND_MANAGER.set(make_unique(XWaylandManager::new()));
    G_XWAYLAND.set(make_unique(XWayland::new(true)));
    assert!(G_XWAYLAND.pin().enabled());
    let display_name = G_XWAYLAND.pin().server.get().display();
    let ready = w.run_until(30_000, || {
        let x = G_XWAYLAND.pin();
        x.wm.valid() || !x.server.valid()
    });
    if !G_XWAYLAND.pin().wm.valid() {
        // the stand-in exits with 77 when the namespaces cannot be created
        eprintln!(
            "skipped: Xwayland did not become ready (ready: {ready}); no unprivileged namespaces?"
        );
        return;
    }

    // an X client on the private socket
    let stream = UnixStream::connect(socket_dir.join(format!("X{display_name}")))
        .expect("connect to Xwayland");
    let (stream, _) = DefaultStream::from_unix_stream(stream).expect("stream");
    let x = RustConnection::connect_to_stream(stream, 0).expect("X setup");
    let x_root = x.setup().roots[0].root;

    let first = x_window(&x, x_root, KIOSK_CLASS, (200, 150));
    let kiosk_window = window_of(&w, first);

    // classification: the kiosk window, on the kiosk output's hidden workspace
    assert!(is_kiosk_window(&kiosk_window));
    assert!(!is_kiosk_secondary(&kiosk_window));
    assert!(kiosk_window.monitor.get() == kiosk.downgrade());
    assert!(kiosk_window.workspace.get() == kiosk.active_workspace.get());
    assert!(kiosk_window.workspace.get().is_kiosk());
    // fullscreen at the output's size
    assert!(fullscreen().is_fullscreen(&kiosk_window));
    // and the X window stands where the kiosk output is in Xwayland's layout, at the output's size
    let kiosk_xwayland = kiosk.xwayland_position.get();
    let geometry = |window: u32| {
        let reply = x
            .get_geometry(window)
            .expect("get_geometry")
            .reply()
            .expect("geometry");
        (
            i32::from(reply.x),
            i32::from(reply.y),
            u32::from(reply.width),
            u32::from(reply.height),
        )
    };
    let expected = (kiosk_xwayland.x as i32, kiosk_xwayland.y as i32, 1920, 1080);
    assert!(
        w.run_until(10_000, || geometry(first) == expected),
        "the X window's geometry is {:?}, expected {expected:?} (the kiosk output's xwayland_position and size)",
        geometry(first)
    );

    // a window of another class is no kiosk program's: it stays on the desktop
    let other = window_of(&w, x_window(&x, x_root, "PlainSplash", (200, 150)));
    assert!(!is_kiosk_window(&other));
    assert!(!is_kiosk_secondary(&other));
    assert!(other.monitor.get() != kiosk.downgrade());
    assert!(!fullscreen().is_fullscreen(&other));

    // a second ordinary window of the kiosk program is treated as a dialog: on the desktop, floating, unfocused
    let second_window = window_of(&w, x_window(&x, x_root, KIOSK_CLASS, (300, 200)));
    assert!(is_kiosk_secondary(&second_window));
    assert!(!is_kiosk_window(&second_window));
    assert!(second_window.monitor.get() == desktop.downgrade());
    assert!(second_window.is_floating());
    assert!(!fullscreen().is_fullscreen(&second_window));
    // the first one is still the kiosk window
    assert!(is_kiosk_window(&kiosk_window));

    rule_engine().unregister_rule(&upcast!(window_rule, dyn IRule));
    drop(x);
    drop(listeners);
}
