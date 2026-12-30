// HyperWM test (fleet Picture and tools, unit hidden-windows): home, the windows under the desktop
// (docs/HOME.md sections 2, 3 and 7), on the in-process compositor of the input manager's tests: one 1920x1080 monitor
// with a fake output, windows on a test backend with real client surfaces, the embedded test shell where a test needs
// the events, the overview's manager with fixture fonts and entries where a test needs it, and the session lock
// manager. The renderer's part is checked without a GPU: the fullscreen branch that leaves out the shell's Panel layer
// (`workspace_drawn_fullscreen`) and the frame events of a backendless renderer (`send_frame_events_to_workspace`) read
// by real client frame callbacks. Nothing touches the user's session, devices or files.
//
// Expected values come from docs/HOME.md (the owner's decisions and the proposed defaults the fleet started with),
// the embedding contract (crates/embed: `HomeState`, `Event::Home`, `OutputInfo::home`) and the window
// animation controller (the close animation's goal: popin about the window's centre, opacity 0), never from running
// the code under test.

mod embed_support;
mod input_support;

use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;

use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::config::shared::actions::config_actions;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::{
    FOCUS_REASON_CLICK, FOCUS_REASON_DISPATCH_FOCUSWINDOW, FOCUS_REASON_FFM, FOCUS_REASON_KEYBIND,
    FOCUS_REASON_UNMAP_WINDOW_TILING, focus_state,
};
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::view::types::geometric::GeometricValueType;
use hyperwm_compositor::desktop::view::window::window::{
    ALLOW_FLOATING, INPUT_EXTENTS, RESERVED_EXTENTS, WindowAlpha, WindowState,
};
use hyperwm_compositor::embed::model::{output_id, output_info, window_info};
use hyperwm_compositor::embed::registration::start_shell;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::home::hidden_state::{
    HiddenReason, hidden_reasons, set_reason, window_going_under, window_hidden,
    window_out_of_reach,
};
use hyperwm_compositor::home::home_manager::{
    self, G_HOME_MANAGER, HomeManager, home_state, is_home,
};
use hyperwm_compositor::ipc::s1::s1::Socket1;
use hyperwm_compositor::ipc::s2::s2::{Socket2, sock};
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::overview::actions as overview_actions;
use hyperwm_compositor::overview::apps::AppIdentities;
use hyperwm_compositor::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use hyperwm_compositor::overview::model::{self as overview_model, address_of};
use hyperwm_compositor::overview::text::FontMeasurer;
use hyperwm_compositor::overview::theme::{ShellSettings, ThemeSource};
use hyperwm_compositor::render::renderer::{
    Renderer, should_render_window, workspace_drawn_fullscreen,
};
use hyperwm_compositor::shared_defs::DispatchResult;
use hyperwm_embed::Event;
use hyperwm_embed::OutputId;
use hyperwm_embed::home::HomeState;
use hyperwm_overview::effects::{NavigationOutcome, Notice};
use hyperwm_overview::geometry::Rect;
use hyperwm_test_client::client::wayland::CcWlCallback;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Sp;
use input_support::desktop_state_support::backend_of;
use input_support::*;

/// The fixture's monitor.
const OUTPUT: &str = "TEST-1";
/// Long enough for the default close and open animations and the transitions' margin.
const ANIMATION_MS: u64 = 3000;

/// The compositor with the home manager.
struct Home {
    f: Fixture,
}

impl Drop for Home {
    fn drop(&mut self) {
        G_OVERVIEW_MANAGER.reset();
        G_HOME_MANAGER.reset();
        hyperwm_compositor::home::hidden_state::clear();
        hyperwm_compositor::home::background::reset();
        sock().reset();
    }
}

impl Home {
    /// Animations off: every transition ends at once.
    fn new(name: &str) -> Home {
        Home::with_options(name, &[("animations:enabled", ConfigData::Bool(false))])
    }

    /// The default animations: the transitions run.
    fn animated(name: &str) -> Home {
        Home::with_options(name, &[])
    }

    fn with_options(name: &str, extra: &[(&'static str, ConfigData)]) -> Home {
        let mut options = vec![("input:force_no_accel", ConfigData::Int(1))];
        options.extend_from_slice(extra);
        let mut f = Fixture::new(&format!("home-{name}"), &options);
        f.bind_seat_devices();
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
        f.take_log();
        Home { f }
    }

    /// The overview's manager, as the overview's glue tests make it.
    fn with_overview(&self) {
        G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
            ThemeSource::with_settings(ShellSettings::default(), false),
            FontMeasurer::with_dirs(&[fixture_dir("fonts")]),
            AppIdentities::with_dirs(&[fixture_dir("applications")], &[fixture_dir("icons")]),
        ));
    }

    fn monitor(&self) -> hyperwm_compositor::desktop::desktop_types::MonitorSp {
        self.f.monitor.clone()
    }

    fn dispatch(&self, arg: &str) -> DispatchResult {
        registry().dispatch("home", arg)
    }

    /// A window of `app` mapped over the whole monitor (the layout tiles it).
    fn window(&self, app: &str) -> (WindowSp, Surf) {
        self.f.window(app, CBox::new(0.0, 0.0, 1920.0, 1080.0))
    }

    fn state(&self) -> Option<HomeState> {
        home_state(&self.monitor())
    }

    /// Runs the event loop until `done` holds, at most `ms` milliseconds.
    fn run_until(&self, ms: u64, done: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < deadline {
            if done() {
                return true;
            }
            self.f.run_for(10);
        }
        done()
    }
}

fn fixture_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("home")
        .join(name);
    std::fs::create_dir_all(&dir).expect("fixture directory");
    dir
}

fn shell() -> SharedLog {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    log
}

/// The `Event::Home` the shell got so far.
fn home_events(log: &SharedLog) -> Vec<(OutputId, HomeState)> {
    log.borrow()
        .events_of(0)
        .into_iter()
        .filter_map(|e| match e {
            Event::Home { output, state } => Some((output, state)),
            _ => None,
        })
        .collect()
}

/// A client of socket2 in a private instance directory: what the tools outside the shell read.
struct Events {
    stream: UnixStream,
    data: Vec<u8>,
    seen: usize,
}

impl Events {
    fn new(h: &Home, name: &str) -> Events {
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("home-s2-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("instance directory");
        G_COMPOSITOR
            .pin()
            .instance_path
            .set(dir.to_str().expect("utf-8 path").to_string());
        sock().set(Socket2::create());
        let stream = UnixStream::connect(dir.join(".socket2.sock")).expect("connect");
        stream.set_nonblocking(true).expect("nonblocking");
        let mut events = Events {
            stream,
            data: Vec::new(),
            seen: 0,
        };
        let _ = events.lines(h);
        events
    }

    /// Every socket2 line posted since the last call.
    fn lines(&mut self, h: &Home) -> Vec<String> {
        for _ in 0..3 {
            h.f.display.get_event_loop().dispatch(2).expect("dispatch");
        }
        let mut buffer = [0u8; 65536];
        loop {
            match self.stream.read(&mut buffer) {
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

    /// The `home` events posted since the last call, as `MONITOR,STATE`.
    fn home(&mut self, h: &Home) -> Vec<String> {
        self.lines(h)
            .into_iter()
            .filter_map(|l| l.strip_prefix("home>>").map(str::to_string))
            .collect()
    }
}

/// The `home` field of `monitor`'s object in the reply of `j/monitors`.
fn json_home(monitor: &str) -> bool {
    let json = Socket1::new().invoke("j/monitors");
    let object = json
        .split("\n    \"id\":")
        .find(|o| o.contains(&format!("\"name\": \"{monitor}\"")))
        .unwrap_or_else(|| panic!("no monitor {monitor} in {json}"));
    if object.contains("\"home\": true") {
        true
    } else {
        assert!(object.contains("\"home\": false"), "{object}");
        false
    }
}

/// The `home` line of `monitor`'s block in the reply of `monitors`.
fn text_home(monitor: &str) -> String {
    let text = Socket1::new().invoke("monitors");
    let block = text
        .split("Monitor ")
        .find(|b| b.starts_with(&format!("{monitor} (")))
        .unwrap_or_else(|| panic!("no monitor {monitor} in {text}"));
    block
        .lines()
        .find_map(|l| l.strip_prefix("\thome: "))
        .unwrap_or_else(|| panic!("no home line in {block}"))
        .to_string()
}

/// A second output TEST-2 to the right of the fixture's, with a workspace of its own.
fn second_monitor(h: &Home) -> hyperwm_compositor::desktop::desktop_types::MonitorSp {
    let other = add_monitor(
        "TEST-2",
        1,
        Vector2D::new(1920.0, 0.0),
        &h.f.devices.backend,
    );
    if !other.active_workspace.get().valid() {
        use hyperwm_compositor::state::workspace::state::state;
        use hyperwm_compositor::state::workspace::target::Target;
        use hyperwm_compositor::workspace::abstract_workspace::{
            WorkspaceId, WorkspaceNumberedId, WorkspaceType,
        };
        let target = Target {
            id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(5))),
            address: "5".to_string(),
            display_name: "5".to_string(),
            type_: WorkspaceType::Normal,
        };
        let ws = state().create(&target, other.clone(), true);
        ws.set_visible(true);
        other.active_workspace.set(ws);
    }
    other
}

fn suspended(w: &WindowSp) -> Option<bool> {
    backend_of(w).suspended.get()
}

/// The window's goal box (where the layout puts it).
fn goal(w: &WindowSp) -> CBox {
    w.geometric.geometric_box(GeometricValueType::Goal)
}

// ---------------------------------------------------------------------------
// The dispatcher and the states
// ---------------------------------------------------------------------------

#[test]
fn the_home_dispatcher_sends_the_windows_under_the_desktop_and_brings_them_back() {
    let h = Home::new("dispatcher");
    let log = shell();
    let (a, _sa) = h.window("org.example.a");
    let (b, _sb) = h.window("org.example.b");
    assert!(focus_state().window() == b);
    let monitor = h.monitor();
    let output = output_id(&monitor);

    // show: Entering, then (no animation) Entered at once.
    assert!(h.dispatch("show").success);
    assert_eq!(h.state(), Some(HomeState::Entered));
    assert!(is_home(&monitor));
    assert!(output_info(&monitor).home, "OutputInfo::home");
    for w in [&a, &b] {
        assert!(hidden_reasons(w).home);
        assert!(!hidden_reasons(w).background);
        assert!(window_hidden(w), "not drawn, no frame callbacks");
        assert_eq!(suspended(w), Some(true), "xdg-shell's suspended state");
        assert!(!w.accepts_input(), "no input");
        // WindowInfo::minimized stays the record of the shell's minimize requests (docs/HOME.md section 3).
        assert!(!window_info(w).minimized);
        assert!(!window_info(w).background);
    }
    assert!(
        focus_state().window().is_null(),
        "the focused window is cleared"
    );
    assert_eq!(
        home_events(&log),
        vec![(output, HomeState::Entering), (output, HomeState::Entered)]
    );

    // show again: nothing changes.
    assert!(h.dispatch("show").success);
    assert_eq!(home_events(&log).len(), 2);

    // hide: Leaving, then Left; the windows are back and take input again.
    assert!(h.dispatch("hide").success);
    assert_eq!(h.state(), None);
    assert!(!is_home(&monitor));
    assert!(!output_info(&monitor).home);
    for w in [&a, &b] {
        assert!(!hidden_reasons(w).any());
        assert!(!window_hidden(w));
        assert_eq!(suspended(w), Some(false));
        assert!(w.accepts_input());
        assert_eq!(w.presentation().alpha_value(WindowAlpha::Fade), 1.0);
    }
    assert_eq!(
        home_events(&log)[2..],
        [(output, HomeState::Leaving), (output, HomeState::Left)]
    );
    // The desktop-wide focus goes back to the window the workspace focused last.
    assert!(focus_state().window() == b);

    // toggle (also the empty argument) alternates.
    assert!(h.dispatch("toggle").success);
    assert!(is_home(&monitor));
    assert!(h.dispatch("").success);
    assert!(!is_home(&monitor));
    assert!(h.dispatch(&format!("toggle {OUTPUT}")).success);
    assert!(is_home(&monitor));
}

#[test]
fn the_dispatcher_reports_an_unknown_monitor_and_bad_arguments() {
    let h = Home::new("arguments");
    let (_a, _sa) = h.window("org.example.a");
    let missing = h.dispatch("show DP-9");
    assert!(!missing.success);
    assert_eq!(missing.error, "home: monitor not found");
    let bad = h.dispatch("open");
    assert!(!bad.success);
    assert_eq!(
        bad.error,
        "home: invalid action \"open\" (expected toggle, show or hide)"
    );
    assert!(!is_home(&h.monitor()));
    // The shell reaches the dispatcher through Host::dispatch.
    let log = shell();
    let host = log.borrow().host();
    assert!(host.dispatch("home", "show").is_ok());
    assert!(is_home(&h.monitor()));
}

#[test]
fn a_workspace_without_windows_changes_state_and_events_all_the_same() {
    let h = Home::animated("empty");
    let log = shell();
    assert!(h.dispatch("show").success);
    // No window, no animation: Entered at once.
    assert_eq!(h.state(), Some(HomeState::Entered));
    assert!(h.dispatch("hide").success);
    assert_eq!(h.state(), None);
    assert_eq!(home_events(&log).len(), 4);
}

// ---------------------------------------------------------------------------
// IPC: the socket2 event `home` and the `home` field of `monitors`
// ---------------------------------------------------------------------------

#[test]
fn socket2_posts_home_for_toggle_show_and_hide() {
    let h = Home::new("s2-dispatcher");
    let mut events = Events::new(&h, "dispatcher");
    let (_a, _sa) = h.window("org.example.a");

    // show: entering, then (no animation) entered at once.
    assert!(h.dispatch("show").success);
    assert_eq!(events.home(&h), ["TEST-1,entering", "TEST-1,entered"]);
    // show again: nothing changes, nothing is posted.
    assert!(h.dispatch("show").success);
    assert!(events.home(&h).is_empty());
    // hide: leaving, then left.
    assert!(h.dispatch("hide").success);
    assert_eq!(events.home(&h), ["TEST-1,leaving", "TEST-1,left"]);
    // hide again: nothing.
    assert!(h.dispatch("hide").success);
    assert!(events.home(&h).is_empty());
    // toggle (also the empty argument and an output name) alternates.
    assert!(h.dispatch("toggle").success);
    assert_eq!(events.home(&h), ["TEST-1,entering", "TEST-1,entered"]);
    assert!(h.dispatch("").success);
    assert_eq!(events.home(&h), ["TEST-1,leaving", "TEST-1,left"]);
    assert!(h.dispatch(&format!("toggle {OUTPUT}")).success);
    assert_eq!(events.home(&h), ["TEST-1,entering", "TEST-1,entered"]);
}

#[test]
fn socket2_posts_each_home_state_when_it_starts() {
    let h = Home::animated("s2-animated");
    let mut events = Events::new(&h, "animated");
    let log = shell();
    let (_a, _sa) = h.window("org.example.a");
    let output = output_id(&h.monitor());

    // The windows go under with the close animation: entering now, entered once they are hidden.
    assert!(h.dispatch("show").success);
    assert_eq!(h.state(), Some(HomeState::Entering));
    assert_eq!(events.home(&h), ["TEST-1,entering"]);
    assert!(h.run_until(ANIMATION_MS, || h.state() == Some(HomeState::Entered)));
    assert_eq!(events.home(&h), ["TEST-1,entered"]);

    // They come back with the open animation: leaving now, left once they are in place.
    assert!(h.dispatch("hide").success);
    assert_eq!(h.state(), Some(HomeState::Leaving));
    assert_eq!(events.home(&h), ["TEST-1,leaving"]);
    assert!(h.run_until(ANIMATION_MS, || h.state().is_none()));
    assert_eq!(events.home(&h), ["TEST-1,left"]);

    // The events come at the moments of the embedded shell's `Event::Home`.
    assert_eq!(
        home_events(&log)
            .into_iter()
            .map(|(o, s)| (o == output, s))
            .collect::<Vec<_>>(),
        vec![
            (true, HomeState::Entering),
            (true, HomeState::Entered),
            (true, HomeState::Leaving),
            (true, HomeState::Left)
        ]
    );
}

#[test]
fn socket2_posts_the_end_of_home_by_an_activation() {
    let h = Home::new("s2-activate");
    let mut events = Events::new(&h, "activate");
    let (a, _sa) = h.window("org.example.a");
    let (_b, _sb) = h.window("org.example.b");
    assert!(h.dispatch("show").success);
    assert_eq!(events.home(&h), ["TEST-1,entering", "TEST-1,entered"]);

    // An activation that only marks the window urgent keeps home: no event.
    a.activate(false);
    assert!(events.home(&h).is_empty());
    // One that grants the focus ends it.
    a.activate(true);
    assert!(!is_home(&h.monitor()));
    assert_eq!(events.home(&h), ["TEST-1,leaving", "TEST-1,left"]);
}

#[test]
fn socket2_names_the_output_each_home_event_belongs_to() {
    let h = Home::new("s2-outputs");
    let mut events = Events::new(&h, "outputs");
    let (_a, _sa) = h.window("org.example.a");
    let other = second_monitor(&h);
    let _ = events.lines(&h);

    assert!(h.dispatch("show TEST-2").success);
    assert_eq!(events.home(&h), ["TEST-2,entering", "TEST-2,entered"]);
    assert!(h.dispatch("show TEST-1").success);
    assert_eq!(events.home(&h), ["TEST-1,entering", "TEST-1,entered"]);
    assert!(h.dispatch("hide TEST-2").success);
    assert_eq!(events.home(&h), ["TEST-2,leaving", "TEST-2,left"]);
    assert!(h.dispatch("hide TEST-1").success);
    assert_eq!(events.home(&h), ["TEST-1,leaving", "TEST-1,left"]);

    // An output that is gone posts nothing more: its windows come back without an event, as without `Event::Home`.
    assert!(h.dispatch("show TEST-2").success);
    assert_eq!(events.home(&h), ["TEST-2,entering", "TEST-2,entered"]);
    bus().events.monitor.removed.emit(other.clone());
    assert!(!is_home(&other));
    assert!(events.home(&h).is_empty());
}

#[test]
fn monitors_say_per_output_whether_it_is_home() {
    let h = Home::new("s2-monitors");
    let (_a, _sa) = h.window("org.example.a");
    let _other = second_monitor(&h);

    assert!(!json_home("TEST-1"));
    assert!(!json_home("TEST-2"));
    assert_eq!(text_home("TEST-1"), "no");
    assert_eq!(text_home("TEST-2"), "no");

    assert!(h.dispatch("show TEST-1").success);
    assert!(json_home("TEST-1"));
    assert!(!json_home("TEST-2"));
    assert_eq!(text_home("TEST-1"), "yes");
    assert_eq!(text_home("TEST-2"), "no");

    assert!(h.dispatch("show TEST-2").success);
    assert!(json_home("TEST-1") && json_home("TEST-2"));
    assert!(h.dispatch("hide TEST-1").success);
    assert!(!json_home("TEST-1"));
    assert!(json_home("TEST-2"));
    assert_eq!(text_home("TEST-2"), "yes");
    assert!(h.dispatch("hide TEST-2").success);
    assert!(!json_home("TEST-2"));
}

#[test]
fn monitors_report_home_from_the_start_of_the_transition_to_the_start_of_leaving() {
    let h = Home::animated("s2-monitors-animated");
    let (_a, _sa) = h.window("org.example.a");

    // Entering already counts as home (OutputInfo::home), leaving does not.
    assert!(h.dispatch("show").success);
    assert_eq!(h.state(), Some(HomeState::Entering));
    assert!(json_home(OUTPUT));
    assert!(h.run_until(ANIMATION_MS, || h.state() == Some(HomeState::Entered)));
    assert!(json_home(OUTPUT));
    assert!(h.dispatch("hide").success);
    assert_eq!(h.state(), Some(HomeState::Leaving));
    assert!(!json_home(OUTPUT));
    assert_eq!(text_home(OUTPUT), "no");
}

#[test]
fn the_home_events_need_no_socket() {
    // No socket2 (tests, early startup): the transitions run and nothing is posted.
    let h = Home::new("s2-no-socket");
    let (_a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    assert!(is_home(&h.monitor()));
    assert!(h.dispatch("hide").success);
    assert!(!is_home(&h.monitor()));
}

// ---------------------------------------------------------------------------
// The close and open animations
// ---------------------------------------------------------------------------

#[test]
fn the_windows_go_under_with_the_close_animation_and_come_back_with_the_open_animation() {
    let h = Home::animated("animations");
    let (a, _sa) = h.window("org.example.a");
    let place = goal(&a);
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), 1.0);

    assert!(h.dispatch("show").success);
    // The reason is set when the decision is made: no input from now on ...
    assert_eq!(h.state(), Some(HomeState::Entering));
    assert!(hidden_reasons(&a).home);
    assert!(window_out_of_reach(&a));
    assert!(!a.accepts_input());
    // ... but the window close animation draws it until it ends: windows_out to opacity 0, shrinking (popin) about
    // its centre (the window animation controller's animate_out).
    assert!(window_going_under(&a));
    assert!(!window_hidden(&a));
    assert!(
        should_render_window(&a),
        "the renderer draws the close animation"
    );
    assert_ne!(suspended(&a), Some(true));
    assert_eq!(a.presentation().alpha_goal(WindowAlpha::Fade), 0.0);
    let out = goal(&a);
    assert!(
        out.w < place.w && out.h < place.h,
        "the close animation shrinks it"
    );
    assert!(
        ((out.x + out.w / 2.0) - (place.x + place.w / 2.0)).abs() < 1e-6
            && ((out.y + out.h / 2.0) - (place.y + place.h / 2.0)).abs() < 1e-6,
        "about its centre"
    );

    // When it ends, the window is hidden and suspended, back at its place with no opacity.
    assert!(h.run_until(ANIMATION_MS, || h.state() == Some(HomeState::Entered)));
    assert!(window_hidden(&a));
    assert!(!should_render_window(&a), "not drawn under the desktop");
    assert!(!window_going_under(&a));
    assert_eq!(suspended(&a), Some(true));
    assert_eq!(goal(&a), place);
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), 0.0);

    // Back with the window open animation (windowsIn, fade_in): it shows and takes input at once.
    assert!(h.dispatch("hide").success);
    assert_eq!(h.state(), Some(HomeState::Leaving));
    assert!(!hidden_reasons(&a).any());
    assert!(!window_hidden(&a));
    assert!(a.accepts_input());
    assert_eq!(a.presentation().alpha_goal(WindowAlpha::Fade), 1.0);
    assert_eq!(goal(&a), place);
    assert!(h.run_until(ANIMATION_MS, || h.state().is_none()));
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), 1.0);
}

#[test]
fn leaving_while_the_windows_still_go_under_takes_over_without_a_jump() {
    let h = Home::animated("takeover");
    let (a, _sa) = h.window("org.example.a");
    let place = goal(&a);
    assert!(h.dispatch("show").success);
    assert!(window_going_under(&a));
    h.f.run_for(30);
    let alpha = a.presentation().alpha_value(WindowAlpha::Fade);
    let position = a.geometric.geometric_box(GeometricValueType::Current);

    // A later transition takes over from where it is: no warp of the opacity or the position.
    assert!(h.dispatch("hide").success);
    assert_eq!(h.state(), Some(HomeState::Leaving));
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), alpha);
    assert_eq!(
        a.geometric.geometric_box(GeometricValueType::Current),
        position
    );
    assert_eq!(a.presentation().alpha_goal(WindowAlpha::Fade), 1.0);
    assert_eq!(goal(&a), place, "back to its place");

    // And going home again while they come back takes over the other way.
    assert!(h.dispatch("show").success);
    assert_eq!(h.state(), Some(HomeState::Entering));
    assert_eq!(a.presentation().alpha_goal(WindowAlpha::Fade), 0.0);
    assert!(h.run_until(ANIMATION_MS, || h.state() == Some(HomeState::Entered)));
    assert_eq!(goal(&a), place);
}

// ---------------------------------------------------------------------------
// While home
// ---------------------------------------------------------------------------

#[test]
fn hidden_windows_take_no_input_and_are_no_focus_candidates() {
    let h = Home::new("input");
    let (a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    let centre = Vector2D::new(960.0, 540.0);

    // Hit testing skips them.
    let hit = view_state().hit_test().window_at(
        centre,
        RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
        Sp::null(),
    );
    assert!(hit.is_null());

    // The focus following the mouse, a click and the fallback of a closing window are refused.
    for reason in [
        FOCUS_REASON_FFM,
        FOCUS_REASON_CLICK,
        FOCUS_REASON_UNMAP_WINDOW_TILING,
    ] {
        focus_state().full_window_focus(a.clone(), reason, Sp::null(), false);
        assert!(focus_state().window().is_null());
        assert!(is_home(&h.monitor()));
    }

    // cyclenext finds nothing to focus.
    let _ = config_actions::cycle_next(true, None, None, None);
    assert!(focus_state().window().is_null());
    assert!(is_home(&h.monitor()));

    // killactive acts on no window.
    let _ = registry().dispatch("killactive", "");
    assert_eq!(backend_of(&a).closes.get(), 0);
}

#[test]
fn pinned_floating_and_fullscreen_windows_go_under_and_get_no_scanout() {
    let h = Home::new("kinds");
    let (tiled, _st) = h.window("org.example.tiled");
    let (floating, _sf) = h.window("org.example.floating");
    let selector = format!("address:0x{:x}", floating.addr());
    assert!(registry().dispatch("togglefloating", &selector).success);
    assert!(registry().dispatch("pin", &selector).success);
    assert!((floating.state.get() & WindowState::PINNED).any());
    let (full, _su) = h.window("org.example.full");
    fullscreen().set_fullscreen_mode(&full, Some(FullscreenMode::Fullscreen), None, None);
    assert!(fullscreen().is_fullscreen(&full));

    assert!(h.dispatch("show").success);
    for w in [&tiled, &floating, &full] {
        assert!(hidden_reasons(w).home, "{}", w.metadata().app_id());
        assert!(window_hidden(w));
    }
    // The hidden fullscreen window keeps its mode but gets no direct scanout (and so no tearing).
    assert!(fullscreen().is_fullscreen(&full));
    assert_ne!(
        h.monitor().is_solitary_blocked(true) & Monitor::SC_WINDOWED,
        0
    );
    assert!(h.dispatch("hide").success);
    assert_eq!(
        h.monitor().is_solitary_blocked(true) & Monitor::SC_WINDOWED,
        0
    );
}

#[test]
fn an_open_special_workspace_closes_first_and_opening_one_ends_home() {
    let h = Home::new("special");
    let (a, _sa) = h.window("org.example.a");
    let (s, _ss) = h.window("org.example.scratch");
    config_actions::move_to_workspace_str("special:scratch", true, Some(s.clone()))
        .expect("to special");
    let _ = registry().dispatch("togglespecialworkspace", "scratch");
    assert!(h.monitor().active_special_workspace.get().valid());

    assert!(h.dispatch("show").success);
    assert!(
        !h.monitor().active_special_workspace.get().valid(),
        "closed first"
    );
    assert!(hidden_reasons(&a).home);
    assert!(
        !hidden_reasons(&s).home,
        "the special workspace's windows are not on the home workspace"
    );

    // Opening it while home ends home.
    let _ = registry().dispatch("togglespecialworkspace", "scratch");
    assert!(h.monitor().active_special_workspace.get().valid());
    assert!(!is_home(&h.monitor()));
    assert!(!hidden_reasons(&a).any());
}

// ---------------------------------------------------------------------------
// Leaving home
// ---------------------------------------------------------------------------

#[test]
fn activating_a_hidden_window_ends_home_and_focuses_it() {
    let h = Home::new("activate");
    let log = shell();
    let (a, _sa) = h.window("org.example.a");
    let (b, _sb) = h.window("org.example.b");
    assert!(h.dispatch("show").success);

    // An activation that only marks the window urgent (misc:focus_on_activate off) keeps home.
    a.activate(false);
    assert!(is_home(&h.monitor()));
    assert!(focus_state().window().is_null());

    // An activation that grants the focus (foreign-toplevel's activate, xdg-activation with a token) ends home.
    a.activate(true);
    assert!(!is_home(&h.monitor()));
    assert!(focus_state().window() == a);
    assert!(!hidden_reasons(&b).any(), "every window comes back");
    let states: Vec<HomeState> = home_events(&log).into_iter().map(|(_, s)| s).collect();
    assert_eq!(
        states,
        vec![
            HomeState::Entering,
            HomeState::Entered,
            HomeState::Leaving,
            HomeState::Left
        ]
    );

    // A binding that focuses a window (focuswindow) ends home too.
    assert!(h.dispatch("show").success);
    let _ = registry().dispatch("focuswindow", &format!("address:0x{:x}", b.addr()));
    assert!(!is_home(&h.monitor()));
    assert!(focus_state().window() == b);
}

#[test]
fn foreign_toplevels_unset_minimized_brings_a_hidden_window_back() {
    let h = Home::new("unminimize");
    let (a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    bus().events.window.minimize.emit((a.clone(), true));
    assert!(is_home(&h.monitor()), "set_minimized is the shell's policy");
    bus().events.window.minimize.emit((a.clone(), false));
    assert!(!is_home(&h.monitor()));
    assert!(focus_state().window() == a);
}

#[test]
fn a_new_window_that_takes_the_focus_ends_home() {
    let h = Home::new("new-focus");
    let (a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    let (b, _sb) = h.window("org.example.b");
    assert!(!is_home(&h.monitor()));
    assert!(!hidden_reasons(&a).any());
    assert!(!hidden_reasons(&b).any());
    assert!(focus_state().window() == b);
}

#[test]
fn a_new_window_without_the_focus_maps_already_hidden() {
    let h = Home::new("new-silent");
    let (a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    // A window that does not take the focus (no_initial_focus): hidden at once, home stays.
    let surf = h.f.surface();
    surf.texture.set(Some(true));
    surf.size.set(Vector2D::new(400.0, 300.0));
    surf.surface.send_commit();
    h.f.roundtrip();
    let b = input_support::desktop_state_support::test_window_on(
        "org.example.quiet",
        "quiet",
        None,
        surf.server.clone(),
    );
    b.state.set(b.state.get() | WindowState::NO_INITIAL_FOCUS);
    input_support::desktop_state_support::map(&b);
    assert!(is_home(&h.monitor()));
    assert!(hidden_reasons(&b).home);
    assert!(window_hidden(&b));
    assert!(hidden_reasons(&a).home);
    // It comes back with the others.
    assert!(h.dispatch("hide").success);
    assert!(!hidden_reasons(&b).any());
}

#[test]
fn switching_the_workspace_ends_home_at_once() {
    let h = Home::animated("switch");
    let log = shell();
    let (a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    assert!(h.run_until(ANIMATION_MS, || h.state() == Some(HomeState::Entered)));
    config_actions::change_workspace_str("2").expect("workspace 2");
    // The new workspace shows as usual; home has ended, at once.
    assert_eq!(h.state(), None);
    assert!(!hidden_reasons(&a).any());
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), 1.0);
    let states: Vec<HomeState> = home_events(&log).into_iter().map(|(_, s)| s).collect();
    assert_eq!(states[2..], [HomeState::Leaving, HomeState::Left]);
    // Back on workspace 1 the window shows.
    config_actions::change_workspace_str("1").expect("workspace 1");
    assert!(!window_hidden(&a));
}

#[test]
fn a_window_moved_onto_the_home_workspace_is_hidden_at_once() {
    let h = Home::new("moved");
    let (a, _sa) = h.window("org.example.a");
    let (b, _sb) = h.window("org.example.b");
    config_actions::move_to_workspace_str("2", true, Some(b.clone())).expect("to 2");
    assert!(h.dispatch("show").success);
    assert!(hidden_reasons(&a).home);
    assert!(
        !hidden_reasons(&b).home,
        "another workspace's window stays as it is"
    );
    // Moved onto the home workspace: hidden at once; home does not end.
    config_actions::move_to_workspace_str("1", true, Some(b.clone())).expect("to 1");
    assert!(is_home(&h.monitor()));
    assert!(hidden_reasons(&b).home);
    assert!(window_hidden(&b));
    // Moved away again: it shows on its workspace.
    config_actions::move_to_workspace_str("3", true, Some(b.clone())).expect("to 3");
    assert!(!hidden_reasons(&b).any());
    assert_eq!(b.presentation().alpha_value(WindowAlpha::Fade), 1.0);
}

// ---------------------------------------------------------------------------
// The navigation, the lock and the overview
// ---------------------------------------------------------------------------

#[test]
fn the_home_outcome_toggles_home_unless_a_shell_overlay_is_open() {
    let h = Home::new("outcome");
    let log = shell();
    let (a, _sa) = h.window("org.example.a");
    let home = || {
        overview_actions::notify(&Notice::Navigation {
            output: OUTPUT.to_string(),
            outcome: NavigationOutcome::Home,
        })
    };
    home();
    assert!(is_home(&h.monitor()));
    assert!(hidden_reasons(&a).home);
    // Event::Navigation { Home } comes first, then Event::Home.
    let events = log.borrow().events_of(0);
    let nav = events
        .iter()
        .position(|e| matches!(e, Event::Navigation { .. }))
        .expect("Event::Navigation");
    let entering = events
        .iter()
        .position(|e| {
            matches!(
                e,
                Event::Home {
                    state: HomeState::Entering,
                    ..
                }
            )
        })
        .expect("Event::Home");
    assert!(nav < entering);

    // Again: home ends.
    home();
    assert!(!is_home(&h.monitor()));

    // With one of the shell's overlays open there, the outcome only closes the overlay (the shell's part).
    let host = log.borrow().host();
    host.set_shell_overlay(output_id(&h.monitor()), true)
        .expect("overlay");
    home();
    assert!(!is_home(&h.monitor()));
    host.set_shell_overlay(output_id(&h.monitor()), false)
        .expect("overlay");
    home();
    assert!(is_home(&h.monitor()));
}

#[test]
fn the_overviews_hand_over_starts_the_close_animation_where_the_flights_left_the_windows() {
    let h = Home::animated("hand-over");
    h.with_overview();
    let (a, _sa) = h.window("org.example.a");
    let place = goal(&a);
    let address = address_of(&a);
    // Where the flights left the window (output-local), as the overview's go_home leaves it.
    let left = Rect::new(400.0, 300.0, 640.0, 360.0);
    G_OVERVIEW_MANAGER
        .pin()
        .overviews
        .borrow_mut()
        .shared
        .home_from
        .push((OUTPUT.to_string(), vec![(address, left)]));
    overview_actions::notify(&Notice::Navigation {
        output: OUTPUT.to_string(),
        outcome: NavigationOutcome::Home,
    });
    assert_eq!(h.state(), Some(HomeState::Entering));
    // The animation starts there (the monitor is at the origin) and shrinks about that box's centre.
    let current = a.geometric.geometric_box(GeometricValueType::Current);
    assert_eq!(current, CBox::new(400.0, 300.0, 640.0, 360.0));
    let out = goal(&a);
    assert!(((out.x + out.w / 2.0) - 720.0).abs() < 1e-6);
    assert!(((out.y + out.h / 2.0) - 480.0).abs() < 1e-6);
    assert!(
        G_OVERVIEW_MANAGER
            .pin()
            .overviews
            .borrow()
            .shared
            .home_from
            .is_empty(),
        "taken"
    );
    // At the end it is back at its place, hidden.
    assert!(h.run_until(ANIMATION_MS, || h.state() == Some(HomeState::Entered)));
    assert_eq!(goal(&a), place);
}

#[test]
fn the_dispatcher_and_the_outcome_do_nothing_while_locked_and_home_survives_the_lock() {
    let h = Home::new("lock");
    let (a, _sa) = h.window("org.example.a");
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(h.dispatch("show").success);
    assert!(!is_home(&h.monitor()));
    overview_actions::notify(&Notice::Navigation {
        output: OUTPUT.to_string(),
        outcome: NavigationOutcome::Home,
    });
    assert!(!is_home(&h.monitor()));
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();

    assert!(h.dispatch("show").success);
    assert!(is_home(&h.monitor()));
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    // Home keeps its state under the lock; the dispatcher does nothing.
    assert!(h.dispatch("hide").success);
    assert!(is_home(&h.monitor()));
    assert!(hidden_reasons(&a).home);
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    assert!(is_home(&h.monitor()));
    assert!(h.dispatch("hide").success);
    assert!(!is_home(&h.monitor()));
}

// The review of the session's security: a focus request that would bring a hidden window back (a binding, the
// `focuswindow` dispatcher, an activation) does nothing while the session is locked: home keeps its state under the
// lock, and a window in the background stays there (docs/HOME.md section 2.5). After the unlock the same request
// brings the window back.
#[test]
fn no_focus_request_brings_a_hidden_window_back_while_locked() {
    let h = Home::new("lock-focus");
    let (a, _sa) = h.window("org.example.a");
    let (b, _sb) = h.window("org.example.b");
    set_reason(&b, HiddenReason::Background, true, false);
    assert!(h.dispatch("show").success);
    assert!(is_home(&h.monitor()));
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    for w in [&a, &b] {
        focus_state().full_window_focus(
            w.clone(),
            FOCUS_REASON_DISPATCH_FOCUSWINDOW,
            Sp::null(),
            false,
        );
        focus_state().raw_window_focus(w.clone(), FOCUS_REASON_KEYBIND);
    }
    assert!(is_home(&h.monitor()), "home keeps its state under the lock");
    assert!(hidden_reasons(&a).home);
    assert!(
        hidden_reasons(&b).background,
        "the window in the background stays there"
    );
    assert!(window_out_of_reach(&a) && window_out_of_reach(&b));
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();

    focus_state().full_window_focus(
        a.clone(),
        FOCUS_REASON_DISPATCH_FOCUSWINDOW,
        Sp::null(),
        false,
    );
    assert!(
        !is_home(&h.monitor()),
        "after the unlock the request brings the window back"
    );
    assert!(!window_out_of_reach(&a));
    assert!(focus_state().window() == a);
    assert!(
        hidden_reasons(&b).background,
        "a window in the background comes back only on its own request"
    );
}

#[test]
fn the_overview_from_home_shows_the_windows_live_and_returns_to_home() {
    let h = Home::new("overview");
    h.with_overview();
    let (a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    assert!(window_hidden(&a));

    // The overview's model keeps the windows under the desktop (they show in their covers) and says the output is
    // home.
    let model = overview_model::snapshot();
    assert!(model.windows.iter().any(|w| w.address == address_of(&a)));
    assert!(model.monitors.iter().any(|m| m.name == OUTPUT && m.home));

    // Opened: the covers show the hidden windows live: not suspended, frame callbacks, still no input.
    assert!(registry().dispatch("overview", "open").success);
    assert!(G_OVERVIEW_MANAGER.pin().shows(OUTPUT));
    assert!(hidden_reasons(&a).home);
    assert!(!window_hidden(&a));
    assert_eq!(suspended(&a), Some(false));
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), 1.0);
    assert!(is_home(&h.monitor()));

    // Closed without a launch: back to home, hidden and suspended again.
    overview_actions::notify(&Notice::Closed {
        output: OUTPUT.to_string(),
        launched: false,
    });
    assert!(is_home(&h.monitor()));
    assert!(window_hidden(&a));
    assert_eq!(suspended(&a), Some(true));
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), 0.0);

    // Opened again and closed with a launch: home ends at once.
    overview_actions::notify(&Notice::Opened {
        output: OUTPUT.to_string(),
    });
    assert!(!window_hidden(&a));
    overview_actions::notify(&Notice::Closed {
        output: OUTPUT.to_string(),
        launched: true,
    });
    assert!(!is_home(&h.monitor()));
    assert!(!hidden_reasons(&a).any());
    assert_eq!(a.presentation().alpha_value(WindowAlpha::Fade), 1.0);
}

#[test]
fn a_swipe_from_home_brings_no_flights_in() {
    let h = Home::new("no-flights");
    h.with_overview();
    let (_a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    let mgr = G_OVERVIEW_MANAGER.pin();
    mgr.refresh_model();
    assert!(
        mgr.overviews
            .borrow()
            .outputs
            .get(OUTPUT)
            .is_some_and(|o| o.home)
    );
    mgr.run(|overviews, now| {
        overviews.navigation_begin(
            OUTPUT,
            hyperwm_overview::geometry::Point::new(960.0, 1079.0),
            now,
        )
    });
    let wants = mgr
        .overviews
        .borrow()
        .navigation
        .swipe
        .as_ref()
        .map(|s| s.wants_live_tile);
    assert_eq!(wants, Some(false));
}

#[test]
fn several_outputs_have_their_own_home() {
    let h = Home::new("outputs");
    let (a, _sa) = h.window("org.example.a");
    let other = second_monitor(&h);
    assert!(h.dispatch("show TEST-1").success);
    assert!(is_home(&h.monitor()));
    assert!(!is_home(&other));
    assert!(hidden_reasons(&a).home);
    // Home on the other output leaves this one as it is.
    assert!(h.dispatch("show TEST-2").success);
    assert!(is_home(&other));
    assert!(h.dispatch("hide TEST-2").success);
    assert!(is_home(&h.monitor()));
    let _ = home_manager::NAME;
}

#[test]
fn a_kiosk_output_has_no_home() {
    let h = Home::new("kiosk");
    let (_a, _sa) = h.window("org.example.a");
    h.monitor().active_monitor_rule.borrow_mut().kiosk = true;
    assert!(h.dispatch("show").success);
    assert!(!is_home(&h.monitor()));
    assert!(!home_manager::enter(&h.monitor()));
}

#[test]
fn a_window_that_closes_under_the_desktop_maps_again_with_input() {
    let h = Home::new("remap");
    let (a, _sa) = h.window("org.example.a");
    assert!(h.dispatch("show").success);
    assert!(!a.accepts_input());
    backend_of(&a).base.events.unmap.emit(());
    assert!(!hidden_reasons(&a).any());
    assert_eq!(
        a.presentation().alpha_value(WindowAlpha::Fade),
        0.0,
        "no fading copy on screen"
    );
    assert!(h.dispatch("hide").success);
    input_support::desktop_state_support::map(&a);
    assert!(a.accepts_input());
    assert!(!window_hidden(&a));
}

// ---------------------------------------------------------------------------
// The renderer and the frame clock while windows are hidden
// ---------------------------------------------------------------------------

#[test]
fn home_with_a_fullscreen_window_draws_the_panel_layer() {
    // docs/HOME.md section 3: the panels and the top layer are drawn while home; docs/BACKGROUND.md section 3.1: a
    // hidden fullscreen window does not make its workspace fullscreen. The renderer adds the shell's Panel layer over
    // the windows unless it takes the fullscreen branch (`workspace_drawn_fullscreen`, docs/PICTURE.md section 4.8).
    let h = Home::animated("panel-over-fullscreen");
    let (full, _sf) = h.window("org.example.full");
    fullscreen().set_fullscreen_mode(&full, Some(FullscreenMode::Fullscreen), None, None);
    assert!(fullscreen().is_fullscreen(&full));
    let workspace = full.workspace.get();
    assert!(workspace.valid());
    assert!(
        workspace_drawn_fullscreen(&workspace),
        "no Panel layer over a fullscreen window in reach"
    );

    // From the decision on (the reason is set before the close animation ends) the Panel layer is drawn, ...
    assert!(h.dispatch("show").success);
    assert_eq!(h.state(), Some(HomeState::Entering));
    assert!(window_out_of_reach(&full));
    assert!(!workspace_drawn_fullscreen(&workspace));
    // ... and once the window is under the desktop, while it keeps its fullscreen mode.
    assert!(h.run_until(ANIMATION_MS, || h.state() == Some(HomeState::Entered)));
    assert!(window_hidden(&full));
    assert!(fullscreen().is_fullscreen(&full));
    assert!(
        fullscreen().has_fullscreen_workspace(&workspace, true),
        "the mode stays"
    );
    assert!(
        !workspace_drawn_fullscreen(&workspace),
        "the Panel layer is drawn while home"
    );

    // Back from home: the fullscreen branch again.
    assert!(h.dispatch("hide").success);
    assert!(!window_out_of_reach(&full));
    assert!(workspace_drawn_fullscreen(&workspace));

    // The background reason does the same (docs/BACKGROUND.md section 3.1).
    set_reason(&full, HiddenReason::Background, true, false);
    assert!(window_out_of_reach(&full));
    assert!(!workspace_drawn_fullscreen(&workspace));
    set_reason(&full, HiddenReason::Background, false, false);
    assert!(workspace_drawn_fullscreen(&workspace));
}

#[test]
fn a_fullscreen_window_in_reach_keeps_the_fullscreen_branch_beside_a_hidden_one() {
    // Only the windows out of reach are left out: another fullscreen window on the workspace still makes it fullscreen.
    let h = Home::new("fullscreen-beside-hidden");
    let (tiled, _st) = h.window("org.example.tiled");
    let (full, _sf) = h.window("org.example.full");
    fullscreen().set_fullscreen_mode(&full, Some(FullscreenMode::Fullscreen), None, None);
    let workspace = full.workspace.get();
    set_reason(&tiled, HiddenReason::Background, true, false);
    assert!(window_out_of_reach(&tiled));
    assert!(!window_out_of_reach(&full));
    assert!(workspace_drawn_fullscreen(&workspace));
}

/// A frame callback requested on `surf` and committed; the returned counter counts its `done` events.
fn frame_callback(h: &Home, surf: &Surf) -> (Sp<CcWlCallback>, std::rc::Rc<std::cell::Cell<u32>>) {
    let done = std::rc::Rc::new(std::cell::Cell::new(0));
    let callback = CcWlCallback::new(surf.surface.send_frame().expect("wl_surface.frame"));
    let d = done.clone();
    callback.set_done(move |_, _| d.set(d.get() + 1));
    surf.surface.send_commit();
    h.f.roundtrip();
    (callback, done)
}

/// `send_frame_events_to_workspace` for `w`'s workspace on the fixture's monitor, then a roundtrip.
fn send_frame_events(h: &Home, w: &WindowSp) {
    Renderer::default().send_frame_events_to_workspace(
        &h.monitor(),
        &w.workspace.get(),
        &steady_now(),
    );
    h.f.roundtrip();
}

#[test]
fn hidden_windows_get_no_frame_callbacks() {
    // docs/HOME.md section 2.2 and docs/BACKGROUND.md section 3.1: a hidden window gets no frame callbacks (and is not
    // drawn: `should_render_window`); it gets them again when it comes back.
    let h = Home::new("frame-callbacks");
    let (a, sa) = h.window("org.example.a");

    // Shown: the frame events reach it.
    let (_cb, done) = frame_callback(&h, &sa);
    send_frame_events(&h, &a);
    assert_eq!(done.get(), 1, "a shown window gets its frame callback");

    // Under the desktop: not drawn, and the callback stays pending.
    assert!(h.dispatch("show").success);
    assert!(window_hidden(&a));
    assert!(!should_render_window(&a));
    let (_cb, done) = frame_callback(&h, &sa);
    send_frame_events(&h, &a);
    assert_eq!(done.get(), 0, "no frame callback under the desktop");

    // Back: the pending callback is answered by the next frame.
    assert!(h.dispatch("hide").success);
    assert!(!window_hidden(&a));
    send_frame_events(&h, &a);
    assert_eq!(done.get(), 1, "the frame callback after coming back");

    // In the background: the same.
    set_reason(&a, HiddenReason::Background, true, false);
    assert!(window_hidden(&a));
    assert!(!should_render_window(&a));
    let (_cb, done) = frame_callback(&h, &sa);
    send_frame_events(&h, &a);
    assert_eq!(done.get(), 0, "no frame callback in the background");
    set_reason(&a, HiddenReason::Background, false, false);
    send_frame_events(&h, &a);
    assert_eq!(done.get(), 1);
}
