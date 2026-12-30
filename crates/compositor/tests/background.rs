// HyperWM tests (fleet Picture and tools, unit hidden-windows): HyperWM's part of the background
// state (docs/BACKGROUND.md sections 3.1, 3.2, 3.10 and 4) on the in-process compositor of the input manager's tests:
// one monitor with a fake output, windows on a test backend with real client surfaces, socket1's requests called as
// handlers, socket2 in a private instance directory under the target directory, the overview's actions as the glue
// applies them, and a fake HyperDE (`org.hyperde.Apps`) on a private dbus-daemon the test starts and stops. Nothing
// touches the user's session, buses, devices or files.
//
// Expected values come from docs/BACKGROUND.md, docs/PICTURE.md section 4.10 (the request and event formats), the
// embedding contract (`WindowInfo::background`) and HyperDE's D-Bus interface (crates/hyperde-dbus), never from
// running the code under test.

mod input_support;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use hyperde_dbus::apps::{AppEntry, AppsHandler, AppsServer};
use hyperde_dbus::zbus;
use hyperde_dbus::zbus::fdo;
use hyperde_dbus::zbus::zvariant::OwnedValue;
use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::config::supplementary::executor::executor::executor;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::{FOCUS_REASON_KEYBIND, focus_state};
use hyperwm_compositor::desktop::view::types::geometric::GeometricValueType;
use hyperwm_compositor::desktop::view::window::window::WindowAlpha;
use hyperwm_compositor::embed::model::window_info;
use hyperwm_compositor::home::background::{
    self, DEFAULT_MAX_BUFFER_SIZE, FROZEN_MAX_BUFFER_SIZE, background_enabled,
    background_freeze_request, background_request, hold_configure, pid_frozen, send_to_background,
    set_background_enabled, window_freezable,
};
use hyperwm_compositor::home::hidden_state::{hidden_reasons, window_hidden, window_in_background};
use hyperwm_compositor::home::home_manager::{G_HOME_MANAGER, HomeManager, is_home};
use hyperwm_compositor::home::launch::{self, set_bus_address};
use hyperwm_compositor::ipc::s1::s1::{OutputFormat, Request, ResponseResult};
use hyperwm_compositor::ipc::s2::s2::{Socket2, sock};
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::overview::actions as overview_actions;
use hyperwm_compositor::overview::model::{self as overview_model, address_of};
use hyperwm_overview::effects::Action;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Sp;
use hyperwm_wayland_server::RawArgument;
use input_support::desktop_state_support::backend_of;
use input_support::*;

/// The compositor with the home manager and socket2 in a private instance directory.
struct Bg {
    f: Fixture,
    events: UnixStream,
    data: Vec<u8>,
    seen: usize,
    _dir: PathBuf,
}

impl Drop for Bg {
    fn drop(&mut self) {
        set_bus_address(None);
        G_HOME_MANAGER.reset();
        hyperwm_compositor::home::hidden_state::clear();
        background::reset();
        sock().reset();
    }
}

impl Bg {
    fn new(name: &str) -> Bg {
        let f = Fixture::new(
            &format!("background-{name}"),
            &[("animations:enabled", ConfigData::Bool(false))],
        );
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("background-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("instance directory");
        G_COMPOSITOR
            .pin()
            .instance_path
            .set(dir.to_str().expect("utf-8 path").to_string());
        sock().set(Socket2::create());
        let events = UnixStream::connect(dir.join(".socket2.sock")).expect("connect");
        events.set_nonblocking(true).expect("nonblocking");
        {
            let registry = registry();
            let registered = registry
                .names()
                .iter()
                .any(|name| registry.origin(name) == Some(DispatcherOrigin::Builtin));
            if !registered {
                register_builtins(&registry);
            }
        }
        G_HOME_MANAGER.set(HomeManager::create());
        let mut bg = Bg {
            f,
            events,
            data: Vec::new(),
            seen: 0,
            _dir: dir,
        };
        let _ = bg.lines();
        bg
    }

    /// The socket2 lines of the background state (`backgroundwindow`, `backgroundthaw`) posted since the last call.
    fn lines(&mut self) -> Vec<String> {
        self.all_lines()
            .into_iter()
            .filter(|l| l.starts_with("background"))
            .collect()
    }

    /// Every socket2 line posted since the last call.
    fn all_lines(&mut self) -> Vec<String> {
        for _ in 0..3 {
            self.f
                .display
                .get_event_loop()
                .dispatch(2)
                .expect("dispatch");
        }
        let mut buffer = [0u8; 65536];
        loop {
            match self.events.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => self.data.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => panic!("read: {e}"),
            }
        }
        let text = String::from_utf8_lossy(&self.data).into_owned();
        let all: Vec<String> = text.lines().map(str::to_string).collect();
        let new = all[self.seen..].to_vec();
        self.seen = all.len();
        new
    }

    /// A window of `app` (pid `pid`) over the monitor.
    fn window(&self, app: &str, pid: i32) -> (WindowSp, Surf) {
        let (w, s) = self.f.window(app, CBox::new(0.0, 0.0, 1920.0, 1080.0));
        backend_of(&w).pid.set(pid);
        (w, s)
    }

    /// The overview's close button (also Clear all, dismissing and Delete) on `w`, as the glue applies it.
    fn overview_close(&self, w: &WindowSp) {
        overview_actions::run(&Action::CloseWindow(address_of(w)));
    }
}

fn text(response: hyperwm_compositor::ipc::s1::s1::Response) -> String {
    match response.result {
        ResponseResult::Text(t) => t,
        ResponseResult::Promise(_) => panic!("a promise"),
    }
}

/// A request from the compositor's own process, as HyperDE's requests count
/// (HyperDE started the compositor: `background::may_switch`).
fn request(command: &str) -> Request {
    Request {
        command: command.to_string(),
        pid: std::process::id() as i32,
        ..Request::default()
    }
}

fn goal(w: &WindowSp) -> CBox {
    w.geometric.geometric_box(GeometricValueType::Goal)
}

// ---------------------------------------------------------------------------
// The switch: socket1's `background [on|off]`
// ---------------------------------------------------------------------------

#[test]
fn the_background_request_reports_and_switches_the_state() {
    let _bg = Bg::new("switch");
    // Off in standalone HyperWM and after a restart until HyperDE sets it.
    assert!(!background_enabled());
    assert_eq!(text(background_request(&request("background"))), "off");
    assert_eq!(text(background_request(&request("background on"))), "ok");
    assert!(background_enabled());
    assert_eq!(text(background_request(&request("background"))), "on");
    let json = Request {
        command: "background".to_string(),
        format: OutputFormat::Json,
        ..Request::default()
    };
    assert_eq!(text(background_request(&json)), "{\"enabled\": true}");
    assert_eq!(text(background_request(&request("background off"))), "ok");
    assert!(!background_enabled());
    assert_eq!(
        text(background_request(&request("background maybe"))),
        "invalid arguments: expected background [on|off]"
    );
    assert_eq!(
        text(background_request(&request("background on now"))),
        "invalid arguments: expected background [on|off]"
    );
    assert!(!background_enabled());
}

// The review of the session's security: the background state is HyperDE's switch (docs/BACKGROUND.md section 4:
// HyperDE sets it at run time; standalone HyperWM leaves it off), and so is freezing a client's optional events.
// HyperDE started the compositor; a peer that is neither the compositor's process nor one of its ancestors, or
// whose process is unknown, may read the state but not change it.
#[test]
fn only_the_session_manager_switches_the_background_state_and_freezes_clients() {
    let _bg = Bg::new("switch-peer");
    let from = |command: &str, pid: i32| Request {
        command: command.to_string(),
        pid,
        ..Request::default()
    };
    // A peer whose process is unknown. (A process that is no ancestor is checked below with a chain of parents of
    // the test's own, so that no other process's procfs entry is read.)
    assert_eq!(
        text(background_request(&from("background on", 0))),
        background::NOT_THE_SESSION_MANAGER
    );
    assert!(!background_enabled());
    assert_eq!(
        text(background_request(&from("background", 0))),
        "off",
        "reading is open"
    );
    assert_eq!(
        text(background_freeze_request(&from("backgroundfreeze 12 1", 0))),
        background::NOT_THE_SESSION_MANAGER
    );
    assert!(!pid_frozen(12));
    // The compositor's own process (HyperDE's requests in process, as in these tests) may.
    let own = std::process::id() as i32;
    assert_eq!(text(background_request(&from("background on", own))), "ok");
    assert!(background_enabled());
    assert_eq!(text(background_request(&from("background off", own))), "ok");

    // The ancestors of the compositor may; nobody else (a child of it, another process), init neither.
    let parents = |pid: i32| match pid {
        500 => Some(400),
        400 => Some(300),
        300 => Some(1),
        600 => Some(500),
        _ => None,
    };
    for (pid, allowed) in [
        (500, true),
        (400, true),
        (300, true),
        (600, false),
        (1, false),
        (0, false),
        (-3, false),
        (77, false),
    ] {
        assert_eq!(
            background::may_switch_with(pid, 500, parents),
            allowed,
            "peer {pid}"
        );
    }
    // A chain that loops ends.
    assert!(!background::may_switch_with(9, 500, |pid| Some(
        if pid == 500 { 400 } else { 500 }
    )));
}

#[test]
fn the_freeze_request_takes_a_pid_and_one_or_zero() {
    let _bg = Bg::new("freeze-args");
    const USAGE: &str = "invalid arguments: expected backgroundfreeze <pid> 1|0";
    for bad in [
        "backgroundfreeze",
        "backgroundfreeze 12",
        "backgroundfreeze x 1",
        "backgroundfreeze 0 1",
        "backgroundfreeze 12 2",
        "backgroundfreeze 12 1 1",
    ] {
        assert_eq!(
            text(background_freeze_request(&request(bad))),
            USAGE,
            "{bad}"
        );
    }
    assert_eq!(
        text(background_freeze_request(&request("backgroundfreeze 12 1"))),
        "ok"
    );
    assert!(pid_frozen(12));
    assert_eq!(
        text(background_freeze_request(&request("backgroundfreeze 12 0"))),
        "ok"
    );
    assert!(!pid_frozen(12));
}

// ---------------------------------------------------------------------------
// Entering and leaving the background
// ---------------------------------------------------------------------------

#[test]
fn the_overviews_close_action_closes_while_the_switch_is_off_and_sends_to_the_background_while_on()
{
    let mut bg = Bg::new("close-action");
    let (a, _sa) = bg.window("org.example.a", 4100);
    let (b, _sb) = bg.window("org.example.b", 4101);
    let _ = bg.lines();

    // Off (no zram): the close request as before.
    bg.overview_close(&a);
    assert_eq!(backend_of(&a).closes.get(), 1);
    assert!(!window_in_background(&a));

    // On: the window goes to the background instead; its app keeps running (no close request).
    set_background_enabled(true);
    bg.overview_close(&b);
    assert_eq!(backend_of(&b).closes.get(), 0);
    assert!(window_in_background(&b));
    assert!(hidden_reasons(&b).background);
    assert!(window_hidden(&b), "not drawn, no frame callbacks");
    assert_eq!(backend_of(&b).suspended.get(), Some(true), "suspended");
    assert!(!b.accepts_input());
    assert!(window_info(&b).background, "WindowInfo::background");
    // It leaves the overview.
    assert!(
        !overview_model::windows()
            .iter()
            .any(|w| w.address == address_of(&b))
    );
    assert!(
        overview_model::windows()
            .iter()
            .any(|w| w.address == address_of(&a))
    );
    // socket2: `backgroundwindow>>ADDRESS,1,PID,FREEZABLE,APPID`.
    assert_eq!(
        bg.lines(),
        [format!(
            "backgroundwindow>>{:x},1,4101,1,org.example.b",
            b.addr()
        )]
    );

    // Turning the switch off sends no window back.
    set_background_enabled(false);
    assert!(window_in_background(&b));
}

// Every close the user asks the compositor for goes to the background while
// the state is on (decision 4 as extended on 2026-12-29); a dialog and the
// session manager's `requestclose` still ask to close.
#[test]
fn closes_the_user_asks_for_go_to_the_background_while_dialogs_and_requestclose_still_close() {
    let mut bg = Bg::new("user-closes");
    let (a, _sa) = bg.window("org.example.a", 4150);
    let (b, _sb) = bg.window("org.example.b", 4151);
    let (c, _sc) = bg.window("org.example.c", 4152);
    let (d, _sd) = bg.window("org.example.d", 4153);
    let (dialog, _sdl) = bg.window("org.example.c", 4152);
    *backend_of(&dialog).parent.borrow_mut() = c.downgrade();
    let address = |w: &WindowSp| format!("address:0x{:x}", w.addr());
    let _ = bg.lines();

    // Off (no zram): `closewindow` asks the window to close, as before.
    assert!(registry().dispatch("closewindow", &address(&a)).success);
    assert_eq!(backend_of(&a).closes.get(), 1);
    assert!(!window_in_background(&a));

    set_background_enabled(true);
    // On: `closewindow` (the dock, a console) sends the window to the background; its app gets no close request.
    assert!(registry().dispatch("closewindow", &address(&b)).success);
    assert_eq!(backend_of(&b).closes.get(), 0);
    assert!(window_in_background(&b));
    // `killactive` (the usual close key) does the same with the focused window.
    focus_state().full_window_focus(d.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);
    assert!(registry().dispatch("killactive", "").success);
    assert_eq!(backend_of(&d).closes.get(), 0);
    assert!(window_in_background(&d));
    // A dialog gets the close request: its app waits for the dialog's answer.
    assert!(
        registry()
            .dispatch("closewindow", &address(&dialog))
            .success
    );
    assert_eq!(backend_of(&dialog).closes.get(), 1);
    assert!(!window_in_background(&dialog));
    // The session manager's `requestclose` (force stop, the end of the session) always asks to close.
    assert!(registry().dispatch("requestclose", &address(&c)).success);
    assert_eq!(backend_of(&c).closes.get(), 1);
    assert!(!window_in_background(&c));
    // HyperDE heard about the two windows that went to the background, and only about them.
    let lines = bg.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].starts_with(&format!("backgroundwindow>>{:x},1,4151,", b.addr())),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with(&format!("backgroundwindow>>{:x},1,4153,", d.addr())),
        "{lines:?}"
    );
}

#[test]
fn a_tiled_window_in_the_background_leaves_no_hole_and_comes_back_into_the_layout() {
    let bg = Bg::new("layout");
    set_background_enabled(true);
    let (a, _sa) = bg.window("org.example.a", 4200);
    // Alone, a tiled window gets the monitor less the default outer gaps (general:gaps_out 20).
    let alone = CBox::new(20.0, 20.0, 1880.0, 1040.0);
    let (b, _sb) = bg.window("org.example.b", 4201);
    assert!(
        goal(&a).w < alone.w,
        "two tiled windows share the work area"
    );

    send_to_background(&b);
    // The other window takes the whole work area again.
    assert_eq!(goal(&a), alone);
    let space = b.workspace.get().space();
    assert!(
        !space
            .targets()
            .iter()
            .any(|t| t.try_pin().is_some_and(|t| t.window() == b)),
        "it left its space"
    );

    // An activation that grants the focus brings it back into the layout, focused.
    b.activate(true);
    assert!(!window_in_background(&b));
    assert!(!window_hidden(&b));
    assert!(b.accepts_input());
    assert!(focus_state().window() == b);
    assert!(goal(&a).w < alone.w, "they share the work area again");
    assert_eq!(b.presentation().alpha_goal(WindowAlpha::Fade), 1.0);
}

#[test]
fn a_fullscreen_window_does_not_keep_its_workspace_fullscreen_in_the_background() {
    let bg = Bg::new("fullscreen");
    set_background_enabled(true);
    let (a, _sa) = bg.window("org.example.a", 4300);
    fullscreen().set_fullscreen_mode(&a, Some(FullscreenMode::Fullscreen), None, None);
    let ws = a.workspace.get();
    assert!(fullscreen().has_fullscreen_workspace(&ws, true));

    send_to_background(&a);
    assert!(!fullscreen().is_fullscreen(&a));
    assert!(!fullscreen().has_fullscreen_workspace(&ws, true));

    // Its mode comes back with it.
    a.activate(true);
    assert_eq!(
        fullscreen().get_fullscreen_modes(&a).internal,
        FullscreenMode::Fullscreen
    );
}

#[test]
fn activation_brings_a_background_window_back_and_socket2_says_so() {
    let mut bg = Bg::new("activation");
    set_background_enabled(true);
    let (a, _sa) = bg.window("org.example.a", 4400);
    let _ = bg.lines();
    send_to_background(&a);
    let _ = bg.lines();
    // An activation that only marks it urgent does not.
    a.activate(false);
    assert!(window_in_background(&a));
    // foreign-toplevel's activate (force) does.
    a.activate(true);
    assert!(!window_in_background(&a));
    assert_eq!(
        bg.lines(),
        [format!(
            "backgroundwindow>>{:x},0,4400,1,org.example.a",
            a.addr()
        )]
    );
}

#[test]
fn the_end_of_home_does_not_bring_back_a_background_window() {
    let bg = Bg::new("with-home");
    set_background_enabled(true);
    let (a, _sa) = bg.window("org.example.a", 4500);
    let (b, _sb) = bg.window("org.example.b", 4501);
    send_to_background(&b);
    assert!(registry().dispatch("home", "show").success);
    assert!(hidden_reasons(&a).home);
    assert!(
        !hidden_reasons(&b).home,
        "already hidden: it stays in the background"
    );
    assert!(registry().dispatch("home", "hide").success);
    assert!(!hidden_reasons(&a).any());
    assert!(window_in_background(&b));
    assert!(window_hidden(&b));

    // A background window activated while its output is home brings everything back.
    assert!(registry().dispatch("home", "show").success);
    b.activate(true);
    assert!(!is_home(&bg.f.monitor));
    assert!(!hidden_reasons(&a).any());
    assert!(!hidden_reasons(&b).any());
    assert!(focus_state().window() == b);
}

#[test]
fn a_window_that_closes_in_the_background_leaves_it_and_leaves_no_fading_copy() {
    let mut bg = Bg::new("close-in-background");
    set_background_enabled(true);
    let (a, sa) = bg.window("org.example.a", 4600);
    send_to_background(&a);
    let _ = bg.lines();
    // The window closes by itself (its app quit): no copy fades out on screen.
    input_support::desktop_state_support::backend_of(&a)
        .base
        .events
        .unmap
        .emit(());
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), 0.0);
    let lines = bg.lines();
    assert!(
        lines.contains(&format!(
            "backgroundwindow>>{:x},0,4600,1,org.example.a",
            a.addr()
        )),
        "{lines:?}"
    );
    assert!(!hidden_reasons(&a).any());
    drop(sa);
}

#[test]
fn a_kiosk_window_or_a_switch_off_closes_as_usual() {
    let bg = Bg::new("kiosk-off");
    let (a, _sa) = bg.window("org.example.a", 4700);
    assert!(!send_to_background(&a), "switch off");
    set_background_enabled(true);
    assert!(send_to_background(&a));
    assert!(send_to_background(&a), "a window already there stays");
}

// ---------------------------------------------------------------------------
// Freezing (the optional battery saver for HyperTK apps)
// ---------------------------------------------------------------------------

#[test]
fn a_client_bound_to_a_broadcast_global_is_not_freezable() {
    let mut bg = Bg::new("freezable");
    set_background_enabled(true);
    let (a, _sa) = bg.window("org.example.a", 4800);
    assert!(window_freezable(&a));
    // ext-idle-notify sends its events to every client that binds it.
    let _idle = bg.f.bind(
        &hyperwm_test_client::client::ext_idle_notify_v1::EXT_IDLE_NOTIFIER_V1_INTERFACE,
        2,
    );
    bg.f.roundtrip();
    assert!(!window_freezable(&a));
    let _ = bg.lines();
    send_to_background(&a);
    assert_eq!(
        bg.lines(),
        [format!(
            "backgroundwindow>>{:x},1,4800,0,org.example.a",
            a.addr()
        )]
    );
}

#[test]
fn a_frozen_client_gets_no_configure_until_it_is_thawed() {
    let bg = Bg::new("held-configure");
    set_background_enabled(true);
    let pid = std::process::id() as i32;
    let (a, _sa) = bg.window("org.example.a", pid);
    send_to_background(&a);
    assert_eq!(
        text(background_freeze_request(&request(&format!(
            "backgroundfreeze {pid} 1"
        )))),
        "ok"
    );
    let before = backend_of(&a).geometry.get();
    a.geometric
        .size_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(800.0, 600.0));
    a.send_window_size(true);
    assert_eq!(backend_of(&a).geometry.get(), before, "held back");
    assert!(hold_configure(&a));

    // Thawed: the held configure goes out.
    assert_eq!(
        text(background_freeze_request(&request(&format!(
            "backgroundfreeze {pid} 0"
        )))),
        "ok"
    );
    assert_eq!(
        backend_of(&a).geometry.get().size(),
        Vector2D::new(800.0, 600.0)
    );
    assert!(!hold_configure(&a));
}

#[test]
fn a_frozen_clients_limit_is_raised_and_a_full_queue_asks_for_a_thaw() {
    let mut bg = Bg::new("queue");
    let pid = std::process::id() as i32;
    let client = bg.f.client.server_client.clone();
    assert_eq!(
        text(background_freeze_request(&request(&format!(
            "backgroundfreeze {pid} 1"
        )))),
        "ok"
    );
    let _ = bg.lines();

    // The client reads nothing: wl_seat's `name` events with 4 KiB names pile up in its queue.
    let seat_id = bg.f.seat.proxy().expect("seat proxy").id();
    let seat = client.get_object(seat_id).expect("server wl_seat");
    let name = "x".repeat(4096);
    let mut sent = 0;
    while client.queued_output_size() <= FROZEN_MAX_BUFFER_SIZE / 2 && sent < 4000 {
        seat.post_event(1, vec![RawArgument::Str(Some(name.clone()))]);
        sent += 1;
    }
    // Beyond the default limit (1 MiB) and still connected: the raised limit holds it.
    assert!(client.queued_output_size() > FROZEN_MAX_BUFFER_SIZE / 2);
    assert!(client.queued_output_size() > DEFAULT_MAX_BUFFER_SIZE);
    assert!(client.is_alive());

    // Past half of the limit: one `backgroundthaw`, until HyperDE freezes it again.
    assert!(background::watch_queues());
    assert_eq!(bg.lines(), [format!("backgroundthaw>>{pid}")]);
    assert!(background::watch_queues());
    assert!(bg.lines().is_empty());
    assert_eq!(
        text(background_freeze_request(&request(&format!(
            "backgroundfreeze {pid} 1"
        )))),
        "ok"
    );
    background::watch_queues();
    assert_eq!(bg.lines(), [format!("backgroundthaw>>{pid}")]);

    // Thawed, the client drains its queue and gets the default limit back.
    assert_eq!(
        text(background_freeze_request(&request(&format!(
            "backgroundfreeze {pid} 0"
        )))),
        "ok"
    );
    for _ in 0..50 {
        bg.f.roundtrip();
        if client.queued_output_size() == 0 {
            break;
        }
    }
    assert!(!background::watch_queues(), "nothing left to watch");
    assert!(client.is_alive());
}

#[test]
fn a_frozen_windows_activation_asks_hyperde_to_thaw_it_first() {
    let mut bg = Bg::new("thaw-on-activation");
    set_background_enabled(true);
    let (a, _sa) = bg.window("org.example.a", 4900);
    send_to_background(&a);
    assert_eq!(
        text(background_freeze_request(&request(
            "backgroundfreeze 4900 1"
        ))),
        "ok"
    );
    let _ = bg.lines();
    a.activate(true);
    assert_eq!(
        bg.lines(),
        [
            "backgroundthaw>>4900".to_string(),
            format!("backgroundwindow>>{:x},0,4900,1,org.example.a", a.addr()),
        ]
    );
}

// ---------------------------------------------------------------------------
// `exec` through HyperDE's LaunchCommand
// ---------------------------------------------------------------------------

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
            .join(format!("background-bus-{tag}-{}", std::process::id()));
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
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One `LaunchCommand` call: the command, the activation token, the environment.
type LaunchCall = (String, String, Vec<String>);

/// HyperDE's apps object as far as `exec` uses it: `LaunchCommand` records its calls and answers pid 4242.
#[derive(Clone, Default)]
struct FakeApps {
    commands: Arc<Mutex<Vec<LaunchCall>>>,
}

impl AppsHandler for FakeApps {
    fn launch(
        &self,
        _caller: Option<String>,
        _desktop_id: String,
        _activation_token: String,
        _options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        Err(fdo::Error::NotSupported("not used by exec".into()))
    }

    fn launch_command(
        &self,
        _caller: Option<String>,
        command: String,
        activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        self.commands.lock().unwrap().push((
            command,
            activation_token,
            hyperde_dbus::apps::option_strs(&options, "environment"),
        ));
        Ok(4242)
    }

    fn running_apps(&self) -> fdo::Result<Vec<AppEntry>> {
        Ok(Vec::new())
    }

    fn force_stop(&self, _app_id: String) -> fdo::Result<()> {
        Ok(())
    }

    fn memory_candidates(&self) -> fdo::Result<Vec<AppEntry>> {
        Ok(Vec::new())
    }

    fn background_enabled(&self) -> bool {
        true
    }
}

#[test]
fn exec_goes_through_hyperdes_launch_command_while_hyperde_owns_its_name() {
    let Some(bus) = Bus::start("exec") else {
        eprintln!("no dbus-daemon: skipped");
        return;
    };
    let _bg = Bg::new("exec");
    G_COMPOSITOR
        .pin()
        .wl_display_socket
        .set("wayland-test".to_string());
    set_bus_address(Some(bus.address.clone()));

    // Without HyperDE on the bus, exec spawns the command itself.
    let pid = executor().pin().spawn_raw("true").expect("spawned");
    assert_ne!(pid, 4242);

    // HyperDE owns its name: the command goes to LaunchCommand with the child's environment, and its pid is
    // HyperDE's answer.
    let apps = FakeApps::default();
    let service = zbus::blocking::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(hyperde_dbus::SESSION_MANAGER_BUS_NAME)
        .unwrap()
        .serve_at(hyperde_dbus::APPS_PATH, AppsServer::new(apps.clone()))
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(executor().pin().spawn("org.example.app --flag"), Some(4242));
    assert_eq!(executor().pin().spawn_raw("org.example.raw"), Some(4242));
    {
        let commands = apps.commands.lock().unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].0, "org.example.app --flag");
        assert_eq!(commands[0].1, "", "no activation token");
        assert!(
            commands[0]
                .2
                .contains(&"WAYLAND_DISPLAY=wayland-test".to_string()),
            "{:?}",
            commands[0].2
        );
        // The rest of the compositor's environment travels too, as a direct spawn
        // would inherit it (HyperDE spawns with its own environment otherwise).
        if let Ok(path) = std::env::var("PATH") {
            assert!(
                commands[0].2.contains(&format!("PATH={path}")),
                "{:?}",
                commands[0].2
            );
        }
        // WAYLAND_DISPLAY comes after the inherited variables, so the instance's
        // socket wins over one the compositor inherited.
        let last_wayland = commands[0]
            .2
            .iter()
            .rev()
            .find(|e| e.starts_with("WAYLAND_DISPLAY="));
        assert_eq!(
            last_wayland.map(String::as_str),
            Some("WAYLAND_DISPLAY=wayland-test")
        );
        assert_eq!(commands[1].0, "org.example.raw");
    }
    // `execr` through the dispatcher too.
    assert!(
        registry()
            .dispatch("execr", "org.example.dispatched")
            .success
    );
    assert_eq!(apps.commands.lock().unwrap().len(), 3);

    // HyperDE gone: the executor spawns again.
    drop(service);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let pid = executor().pin().spawn_raw("true").expect("spawned");
    assert_ne!(pid, 4242);
    assert_eq!(apps.commands.lock().unwrap().len(), 3);
    drop(bus);
    let _ = launch::LAUNCH_DESTINATION;
}

#[test]
fn outside_a_hyperde_session_exec_never_asks_a_bus() {
    let _bg = Bg::new("standalone");
    set_bus_address(None);
    // The configuration-only compositor of a test is no session's compositor: nothing to ask.
    assert_eq!(launch::launch_command("true", &[]), None);
}
