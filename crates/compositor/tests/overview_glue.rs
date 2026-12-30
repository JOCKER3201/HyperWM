// HyperWM test (fleet Overview, unit overview-glue): the compositor's glue of the window overview
// (docs/OVERVIEW.md sections 1, 4, 6, 7 and 12.4.7) on the in-process compositor of the input manager's tests: one
// 1920x1080 monitor with a fake output, simulated input devices (hyperwm-backend's test environment, libinput on
// simulated evdev nodes), windows on a test backend with real client surfaces, the embedded test shell where a test
// needs it, and the overview's manager with fixture fonts and entries (empty directories under the target directory)
// and the shell's default settings (no dconf). Nothing touches the user's session, devices or files.
//
// The two decoration tests port the tests of hyper-shell's decoration-options module (Apache-2.0,
// commit fd0c645; see LICENSES/Apache-2.0.txt and NOTICE) with their names and values: the options come from the
// configuration instead of `j/getoption` replies. Expected values come from hyper-shell's code and tests,
// docs/OVERVIEW.md, the embedding contract (crates/embed) and the evdev codes, never from running the code under test.
//
// Owner (fleet Overview 2): unit overview2-glue; docs/OVERVIEW.md section 14. The tests that clicked the carousel's
// tiles, walked its focus ring with Tab or switched desks with the wheel (`launching_a_desk_switches_the_workspace`,
// `moving_and_closing_windows_reach_the_desktop_model`, `keys_go_to_the_overview_and_to_the_launched_window_after_the_
// hand_back`, `the_wheel_switches_desks_through_the_route`) are removed (section 14) and the rest adapted to a point of
// the work area, Return and Escape. The redesign's tests (section 14.6) are at the end: their expected values come from
// docs/OVERVIEW.md section 13, the layouts (the order their algorithms give the columns and the cycle) and the evdev
// codes, never from running the code under test.

mod embed_support;
mod input_support;

use std::cell::Cell;
use std::rc::Rc;

use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hypertk_evdev::*;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::config::shared::actions::config_actions;
use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::reserved::reserved_area::{ReservedArea, ReservedDynamicType};
use hyperwm_compositor::embed::model::workspace_id;
use hyperwm_compositor::embed::registration::start_shell;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::overview::apps::AppIdentities;
use hyperwm_compositor::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use hyperwm_compositor::overview::model::{self as overview_model, address_of, window_by_address};
use hyperwm_compositor::overview::text::FontMeasurer;
use hyperwm_compositor::overview::theme::{ShellSettings, ThemeSource};
use hyperwm_compositor::overview::{input as overview_input, render};
use hyperwm_compositor::shared_defs::DispatchResult;
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_embed::overview::{OutputStyle, OverviewState};
use hyperwm_embed::{Event, OutputId};
use hyperwm_overview::geometry::Rect;
use hyperwm_overview::model::Decoration;
use hyperwm_overview::overview::{MenuEntry, MenuLevel, Overview, Phase};
use hyperwm_test_client::client::wayland::CcWlCallback;
use hyperwm_utils::math::{CBox, Vector2D};
use input_support::*;

/// The fixture's monitor.
const OUTPUT: &str = "TEST-1";
/// Long enough for the atomic opening (500 ms) and the chrome's fade (150 ms), a launch (336 ms grow and the 120 ms
/// hand-back), a fade out (200 ms) or a dismissed tile's flight.
const SETTLE_MS: u64 = 900;

/// The compositor with the overview's manager, the client's seat devices, a keyboard and a mouse.
struct Glue {
    f: Fixture,
    keyboard: TestInputDevice,
    mouse: TestInputDevice,
}

impl Drop for Glue {
    fn drop(&mut self) {
        // The overview goes before the managers it reads (as in the compositor's teardown).
        G_OVERVIEW_MANAGER.reset();
    }
}

/// The options of these tests: libinput's unaccelerated motion (the simulated mouse's counts are logical pixels), and
/// `extra` on top.
fn options(extra: &[(&'static str, ConfigData)]) -> Vec<(&'static str, ConfigData)> {
    let mut options = vec![("input:force_no_accel", ConfigData::Int(1))];
    options.extend_from_slice(extra);
    options
}

impl Glue {
    fn new(name: &str) -> Glue {
        Glue::with_options(name, &[])
    }

    fn with_options(name: &str, extra: &[(&'static str, ConfigData)]) -> Glue {
        let mut f = Fixture::new(name, &options(extra));
        f.bind_seat_devices();
        // The test keyboard's main block (Escape to Space), and the keys of the overview's key map beyond it
        // (docs/OVERVIEW.md section 13.2 item 7): F10, the arrows, Home, End, Delete and the Menu key (evdev's
        // KEY_COMPOSE, xkb's `Menu`). libinput drops the keys a device does not declare.
        let mut keyboard_spec = InputDeviceSpec::keyboard(&format!("{name} keyboard"));
        keyboard_spec.events.extend(
            [
                KEY_F10,
                KEY_HOME,
                KEY_UP,
                KEY_LEFT,
                KEY_RIGHT,
                KEY_END,
                KEY_DOWN,
                KEY_DELETE,
                KEY_COMPOSE,
            ]
            .map(|key| (EV_KEY, key)),
        );
        let keyboard = f.devices.add(&keyboard_spec);
        let mouse = f
            .devices
            .add(&InputDeviceSpec::mouse(&format!("{name} mouse")));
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
        G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
            ThemeSource::with_settings(ShellSettings::default(), false),
            FontMeasurer::with_dirs(&[fixture_dir("fonts")]),
            AppIdentities::with_dirs(&[fixture_dir("applications")], &[fixture_dir("icons")]),
        ));
        f.take_log();
        Glue { f, keyboard, mouse }
    }

    /// The overview of the fixture's monitor, read.
    fn overview<R>(&self, read: impl FnOnce(&Overview) -> R) -> R {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let overviews = mgr.overviews.borrow();
        read(
            overviews
                .outputs
                .get(OUTPUT)
                .expect("the monitor's overview"),
        )
    }

    fn shows(&self) -> bool {
        G_OVERVIEW_MANAGER.pin().shows(OUTPUT)
    }

    fn dispatch(&self, arg: &str) -> DispatchResult {
        registry().dispatch("overview", arg)
    }

    /// A window of `app` mapped over the whole work area of the active workspace, with a buffer of that size.
    fn window(&self, app: &str) -> (WindowSp, Surf) {
        self.f.window(app, CBox::new(0.0, 0.0, 1920.0, 1080.0))
    }

    /// A window of `app` moved to workspace `id` (made on the focused monitor).
    fn window_on(&self, app: &str, id: i64) -> (WindowSp, Surf) {
        let (window, surf) = self.window(app);
        if id != 1 {
            config_actions::move_to_workspace_str(&id.to_string(), true, Some(window.clone()))
                .expect("moved to its workspace");
        }
        (window, surf)
    }

    fn key(&self, code: u16) {
        self.f.devices.send(&self.keyboard, &[(EV_KEY, code, 1)]);
        self.f.devices.send(&self.keyboard, &[(EV_KEY, code, 0)]);
    }

    fn press(&self) {
        self.f.devices.send(&self.mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    }

    fn release(&self) {
        self.f
            .devices
            .send_settled(&self.mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    }

    /// Moves the mouse to `to` in steps of at most 20 px.
    fn move_mouse(&self, to: Vector2D) {
        let from = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
        let steps = ((to - from).size() / 20.0).ceil().max(1.0) as i32;
        for i in 1..=steps {
            let t = f64::from(i) / f64::from(steps);
            let p = from + (to - from) * t;
            self.f.move_to(&self.mouse, p.x.round(), p.y.round());
        }
    }

    fn click(&self, at: Vector2D) {
        self.move_mouse(at);
        self.press();
        self.release();
    }

    /// The centre of the overview's work area (global): the selected cover's middle once the covers are drawn
    /// (docs/OVERVIEW.md section 13.2 item 10), the background before that. Added by the architect of the fleet
    /// Overview 2 in place of the carousel's `point_on_desk`.
    fn work_area_centre(&self) -> Vector2D {
        self.overview(|o| {
            let area = o.area();
            Vector2D::new(
                (o.origin.x + area.x + area.width / 2.0).round(),
                (o.origin.y + area.y + area.height / 2.0).round(),
            )
        })
    }
}

/// An empty fixture directory under the target directory.
fn fixture_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("overview-glue")
        .join(name);
    std::fs::create_dir_all(&dir).expect("fixture directory");
    dir
}

fn active_workspace(f: &Fixture) -> i64 {
    workspace_id(&f.monitor.active_workspace.get()).0
}

fn keys(log: &[SeatEvent]) -> Vec<(u32, bool)> {
    log.iter()
        .filter_map(|e| match e {
            SeatEvent::Key { key, pressed } => Some((*key, *pressed)),
            _ => None,
        })
        .collect()
}

fn shell() -> SharedLog {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    log
}

fn overview_events(log: &SharedLog) -> Vec<(OutputId, OverviewState)> {
    log.borrow()
        .events_of(0)
        .into_iter()
        .filter_map(|e| match e {
            Event::Overview { output, state } => Some((output, state)),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// the tests of hyper-shell's decoration-options module, as reads of the configuration
// ---------------------------------------------------------------------------

/// The decoration options of hyper-shell's test replies: rounding 10, border 2, gaps "20 12 20 12".
fn decoration_options() -> Vec<(&'static str, ConfigData)> {
    vec![
        ("decoration:rounding", ConfigData::Int(10)),
        ("general:border_size", ConfigData::Int(2)),
        (
            "general:gaps_out",
            ConfigData::CssGap(CssGapData {
                top: 20,
                right: 12,
                bottom: 20,
                left: 12,
            }),
        ),
    ]
}

#[test]
fn the_options_are_read_at_the_start() {
    let g = Glue::with_options("og-deco-start", &decoration_options());
    assert_eq!(
        overview_model::decoration(),
        Decoration {
            rounding: 10,
            border_size: 2,
            // The smallest of the CSS gaps.
            gaps_out: 12,
        }
    );
    // The manager's first model has them: windows are rounded by the rounding, and without a shell the frame's
    // corners are concentric with the windows' (10 + 2 + 12).
    assert_eq!(g.overview(|o| o.window_radius), 10.0);
    assert_eq!(g.overview(|o| o.profile.frame_radius), 24.0);
}

#[test]
fn a_reload_reads_again_and_a_read_during_a_read_reads_once_more() {
    // The options are read in process whenever the model is built: there is no read in flight that could be
    // asked again, so a reload reads once and at once.
    let g = Glue::with_options("og-deco-reload", &decoration_options());
    let set = |name: &str, data: ConfigData| {
        config_mgr()
            .slots
            .get(name)
            .expect("a served option")
            .set_data(data)
    };
    set("decoration:rounding", ConfigData::Int(4));
    set("general:border_size", ConfigData::Int(4));
    set(
        "general:gaps_out",
        ConfigData::CssGap(CssGapData {
            top: 4,
            right: 4,
            bottom: 4,
            left: 4,
        }),
    );
    bus().events.config.reloaded.emit(());
    g.f.run_for(30);
    assert_eq!(g.overview(|o| o.window_radius), 4.0);
    assert_eq!(g.overview(|o| o.profile.frame_radius), 12.0);
    set("decoration:rounding", ConfigData::Int(10));
    set("general:border_size", ConfigData::Int(2));
    set(
        "general:gaps_out",
        ConfigData::CssGap(CssGapData {
            top: 20,
            right: 12,
            bottom: 20,
            left: 12,
        }),
    );
    bus().events.config.reloaded.emit(());
    g.f.run_for(30);
    assert_eq!(
        overview_model::decoration(),
        Decoration {
            rounding: 10,
            border_size: 2,
            gaps_out: 12
        }
    );
    assert_eq!(g.overview(|o| o.window_radius), 10.0);
    // A value that cannot be read: -1 (the shell's `Number.isInteger(value?.int) && value.int >= 0`).
    set("decoration:rounding", ConfigData::Int(-3));
    bus().events.config.reloaded.emit(());
    g.f.run_for(30);
    assert_eq!(overview_model::decoration().rounding, -1);
    // The window radius falls back to dp×16, the frame has square corners.
    assert_eq!(g.overview(|o| o.window_radius), 16.0);
    assert_eq!(g.overview(|o| o.profile.frame_radius), 0.0);
}

// ---------------------------------------------------------------------------
// The model adapter
// ---------------------------------------------------------------------------

#[test]
fn the_model_has_work_areas_client_order_focus_history_buffers_and_rules() {
    let g = Glue::new("og-model");
    g.f.monitor.reserved_area.borrow_mut().add_type_area(
        ReservedDynamicType::Ls,
        &ReservedArea::from_sides(30.0, 0.0, 48.0, 0.0),
    );
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window_on("beta", 2);
    let (c, _sc) = g.window("gamma");
    config_actions::focus(c.clone()).expect("focus gamma");
    config_actions::focus(a.clone()).expect("focus alpha");
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = "3".to_string();
    rule.monitor = OUTPUT.to_string();
    rule.set_enabled(true);
    let rule = workspace_rule_mgr().pin().add(rule);

    let model = overview_model::snapshot();
    assert_eq!(model.monitors.len(), 1);
    let monitor = &model.monitors[0];
    assert_eq!(monitor.name, OUTPUT);
    // The work area: the output minus its reserved areas, output-local.
    assert_eq!(
        monitor.profile.work_area,
        Rect::new(0.0, 30.0, 1920.0, 1002.0)
    );
    assert_eq!(monitor.profile.screen.width, 1920.0);
    assert_eq!(monitor.profile.screen.height, 1080.0);
    // Without a shell: one logical pixel per dp, pointer first (a mouse and a keyboard, no touchscreen).
    assert_eq!(monitor.profile.px_per_dp, 1.0);
    assert!(!monitor.profile.touch_first);
    assert_eq!(monitor.active_workspace, 1);
    assert!(!monitor.shell_overlay_open);
    assert_eq!(model.focused_monitor.as_deref(), Some(OUTPUT));
    // The compositor's client order, bare hex addresses.
    let addresses: Vec<&str> = model.windows.iter().map(|w| w.address.as_str()).collect();
    assert_eq!(addresses, [address_of(&a), address_of(&b), address_of(&c)]);
    assert!(model.windows.iter().all(|w| !w.address.starts_with("0x")));
    assert_eq!(window_by_address(&address_of(&b)), b);
    assert_eq!(window_by_address(&format!("0x{}", address_of(&b))), b);
    assert!(!window_by_address("zz").valid());
    // The focus history: alpha last, gamma before it.
    assert_eq!(model.windows[0].focus_history_id, Some(0));
    assert_eq!(model.windows[2].focus_history_id, Some(1));
    // Workspaces of the windows.
    assert_eq!(model.windows[0].workspace, 1);
    assert_eq!(model.windows[1].workspace, 2);
    // Classes, titles and the buffer's logical size (the test surfaces' textures).
    assert_eq!(model.windows[0].class, "alpha");
    assert_eq!(model.windows[1].title, "beta");
    let buffer = model.windows[0].buffer.expect("a buffer");
    assert_eq!((buffer.width, buffer.height), (1920.0, 1080.0));
    // Workspaces with their monitors.
    assert!(
        model
            .workspaces
            .iter()
            .any(|ws| ws.id == 2 && ws.monitor.as_deref() == Some(OUTPUT))
    );
    // The workspace rules as configured.
    assert!(
        model
            .workspace_rules
            .iter()
            .any(|r| r.workspace == "3" && r.monitor == OUTPUT && r.enabled)
    );
    workspace_rule_mgr().pin().remove(&rule);
}

#[test]
fn hyperwm_s_own_frame_radius_and_touch_first() {
    // rounding + border + the smallest outer gap, square corners at rounding 0 or with an unknown option.
    let deco = |rounding, border_size, gaps_out| Decoration {
        rounding,
        border_size,
        gaps_out,
    };
    assert_eq!(
        overview_model::own_frame_radius(&deco(10, 2, 12), 1.0),
        24.0
    );
    assert_eq!(overview_model::own_frame_radius(&deco(0, 2, 12), 1.0), 0.0);
    assert_eq!(
        overview_model::own_frame_radius(&deco(10, -1, 12), 1.0),
        0.0
    );
    assert_eq!(overview_model::own_frame_radius(&deco(10, 2, -1), 1.0), 0.0);
    // Snapped to whole device pixels (the shell's `cutout_corner_radius`): 7 at scale 1.5 is 7.333….
    assert_eq!(
        overview_model::own_frame_radius(&deco(4, 1, 2), 1.5),
        11.0 / 1.5
    );

    let g = Glue::new("og-touch-first");
    // A mouse and a keyboard but no touchscreen: pointer first.
    assert!(!overview_model::own_touch_first());
    let _touch =
        g.f.devices
            .add(&InputDeviceSpec::touchscreen("og touch-first screen"));
    // A touchscreen beside a mouse and a keyboard, not in tablet mode: still pointer first.
    assert!(!overview_model::own_touch_first());
    assert!(!overview_model::profile(&g.f.monitor).touch_first);
    // In tablet mode: touch first.
    {
        use hyperwm_compositor::managers::tablet_mode_manager::{
            G_TABLET_MODE_MANAGER, TabletModeManager, TabletModeSetting,
        };
        G_TABLET_MODE_MANAGER.set(hyperwm_utils::memory::make_unique(TabletModeManager::new()));
        G_TABLET_MODE_MANAGER.pin().set_mode(TabletModeSetting::On);
        assert!(overview_model::own_touch_first());
        assert!(overview_model::profile(&g.f.monitor).touch_first);
        G_TABLET_MODE_MANAGER.reset();
    }
    assert!(!overview_model::own_touch_first());
}

// ---------------------------------------------------------------------------
// The dispatcher and the configuration
// ---------------------------------------------------------------------------

#[test]
fn the_dispatcher_opens_and_closes_the_overview() {
    let g = Glue::new("og-dispatch");
    let (_a, _sa) = g.window("alpha");
    assert!(!g.shows());
    assert_eq!(g.dispatch("open"), DispatchResult::default());
    // The shell's atomic opening (500 ms, emphasized curve) shows at once and settles into Open.
    assert!(g.shows());
    assert_eq!(g.overview(|o| o.phase), Phase::Opening);
    g.f.run_for(SETTLE_MS);
    assert_eq!(g.overview(|o| o.phase), Phase::Open);
    assert!(g.overview(|o| o.open));
    // `open` again keeps it open.
    g.dispatch("open");
    g.f.run_for(50);
    assert_eq!(g.overview(|o| o.phase), Phase::Open);

    // `close` returns to the desk.
    g.dispatch("close");
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    assert_eq!(g.overview(|o| o.phase), Phase::Closed);

    // `toggle` (also the empty argument) opens and closes, also on a named output.
    g.dispatch("toggle");
    g.f.run_for(SETTLE_MS);
    assert!(g.overview(|o| o.open));
    g.dispatch("");
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    g.dispatch(&format!("toggle {OUTPUT}"));
    g.f.run_for(SETTLE_MS);
    assert!(g.overview(|o| o.open));
    // `close` with an output that does not exist reports it and leaves the overview open.
    let unknown = g.dispatch("close DP-9");
    assert!(!unknown.success);
    assert_eq!(unknown.error, "overview: monitor not found");
    g.f.run_for(50);
    assert!(g.overview(|o| o.open));
    g.dispatch(&format!("close {OUTPUT}"));
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());

    // An output that does not exist, and arguments that do not parse.
    let missing = g.dispatch("open DP-9");
    assert!(!missing.success);
    assert_eq!(missing.error, "overview: monitor not found");
    let bad = g.dispatch("show");
    assert!(!bad.success);
    assert_eq!(
        bad.error,
        "overview: invalid action \"show\" (expected toggle, open or close)"
    );
    assert!(!g.shows());
}

#[test]
fn the_overview_off_leaves_the_dispatcher_and_input_alone() {
    let g = Glue::with_options("og-off", &[("desktop:overview", ConfigData::Bool(false))]);
    let (_a, _sa) = g.window("alpha");
    assert!(!OverviewManager::enabled());
    assert_eq!(g.dispatch("open"), DispatchResult::default());
    g.f.run_for(100);
    assert!(!g.shows());
    assert!(!render::shows_on(&g.f.monitor));
    assert!(render::scene_for(&g.f.monitor).is_none());
    assert!(!overview_input::takes_input_at(
        Vector2D::new(960.0, 540.0),
        &g.f.monitor
    ));
    assert!(!overview_input::holds_keyboard());
}

// ---------------------------------------------------------------------------
// The keyboard focus target and the hand-back
// ---------------------------------------------------------------------------

#[test]
fn closing_without_a_launch_gives_the_keyboard_back() {
    let g = Glue::new("og-keys-back");
    let (a, sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    g.f.take_log();
    // Escape on the running desk returns to it; the window that had the keyboard has it again.
    g.key(KEY_ESC);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    let log = g.f.take_log();
    assert!(
        log.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{log:?}"
    );
    g.key(KEY_B);
    assert_eq!(
        keys(&g.f.take_log()),
        vec![(u32::from(KEY_B), true), (u32::from(KEY_B), false)]
    );
}

// ---------------------------------------------------------------------------
// The session lock
// ---------------------------------------------------------------------------

#[test]
fn a_locked_session_closes_the_overview_and_gives_it_no_input() {
    let g = Glue::new("og-lock");
    let (_a, _sa) = g.window_on("alpha", 1);
    let (_b, _sb) = g.window_on("beta", 2);
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    assert!(g.overview(|o| o.open));
    // Adapted by the architect of the fleet Overview 2: a point of the work area in place of desk 2's tile.
    let on_two = g.work_area_centre();

    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    // Locking closes it at once (the shell's `close_all` on lock) and it no longer holds the keyboard.
    assert!(!g.overview(|o| o.open));
    assert!(!overview_input::holds_keyboard());
    assert!(!overview_input::takes_input_at(on_two, &g.f.monitor));
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    // Nothing opens it while locked, and a click where the overview was launches nothing.
    g.dispatch("open");
    g.f.run_for(100);
    assert!(!g.shows());
    g.click(on_two);
    g.f.run_for(100);
    assert_eq!(active_workspace(&g.f), 1);

    // Unlocked, it opens again.
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    assert!(g.overview(|o| o.open));
}

// ---------------------------------------------------------------------------
// The embedded shell: events, styles and overlay flags
// ---------------------------------------------------------------------------

#[test]
fn the_test_shell_gets_event_overview() {
    let g = Glue::new("og-events");
    let (_a, _sa) = g.window_on("alpha", 1);
    let (_b, _sb) = g.window_on("beta", 2);
    let log = shell();
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    assert_eq!(
        overview_events(&log),
        vec![(OutputId(0), OverviewState::Opened)]
    );
    g.dispatch("close");
    g.f.run_for(SETTLE_MS);
    assert_eq!(
        overview_events(&log),
        vec![
            (OutputId(0), OverviewState::Opened),
            (OutputId(0), OverviewState::Closed { launched: false })
        ]
    );
    // A launch closes it with `launched`: the shell leaves its home screen. Adapted by the architect of the fleet
    // Overview 2: Return launches the selected window (docs/OVERVIEW.md section 13.2 item 7) in place of a click on
    // desk 2's tile.
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    g.key(KEY_ENTER);
    g.f.run_for(SETTLE_MS);
    let events = overview_events(&log);
    assert_eq!(
        events[2..],
        [
            (OutputId(0), OverviewState::Opened),
            (OutputId(0), OverviewState::Closed { launched: true })
        ]
    );
}

#[test]
fn a_shell_style_changes_the_overview_s_density_and_radius() {
    let g = Glue::with_options("og-style", &decoration_options());
    let log = shell();
    let host = log.borrow().host();
    // HyperWM's own style first: one pixel per dp, the decoration radius.
    assert_eq!(g.overview(|o| o.profile.px_per_dp), 1.0);
    assert_eq!(g.overview(|o| o.profile.frame_radius), 24.0);
    host.set_output_style(OutputId(0), Some(OutputStyle::new(2.0, 36.0, true)))
        .expect("a style for the output");
    g.f.run_for(30);
    assert_eq!(g.overview(|o| o.profile.px_per_dp), 2.0);
    assert_eq!(g.overview(|o| o.profile.frame_radius), 36.0);
    assert!(g.overview(|o| o.profile.touch_first));
    // The window radius stays the configured rounding; the shell's dp×16 fallback would scale with the density.
    assert_eq!(g.overview(|o| o.window_radius), 10.0);
    // `None` goes back to HyperWM's own values.
    host.set_output_style(OutputId(0), None).expect("no style");
    g.f.run_for(30);
    assert_eq!(g.overview(|o| o.profile.px_per_dp), 1.0);
    assert_eq!(g.overview(|o| o.profile.frame_radius), 24.0);
    assert!(!g.overview(|o| o.profile.touch_first));
    // The overlay flag reaches the overview (the navigation reads it).
    host.set_shell_overlay(OutputId(0), true)
        .expect("an overlay");
    g.f.run_for(30);
    assert!(g.overview(|o| o.shell_overlay_open));
    host.set_shell_overlay(OutputId(0), false)
        .expect("no overlay");
    g.f.run_for(30);
    assert!(!g.overview(|o| o.shell_overlay_open));
}

// ---------------------------------------------------------------------------
// Frame callbacks and the scene for the renderer
// ---------------------------------------------------------------------------

#[test]
fn frame_callbacks_reach_the_windows_of_the_desks_shown() {
    let g = Glue::new("og-frames");
    let (_a, sa) = g.window_on("alpha", 1);
    let (_b, sb) = g.window_on("beta", 2);
    let done = |surf: &Surf| {
        let flag = Rc::new(Cell::new(false));
        let callback = CcWlCallback::new(surf.surface.send_frame().expect("frame"));
        let d = flag.clone();
        callback.set_done(move |_, _| d.set(true));
        surf.surface.send_commit();
        (flag, callback)
    };
    let (a_done, _ca) = done(&sa);
    let (b_done, _cb) = done(&sb);
    g.f.roundtrip();
    // Closed: nothing is sent (the renderer sends the active workspace's own).
    render::send_frame_callbacks(&g.f.monitor, 1000);
    g.f.roundtrip();
    assert!(!a_done.get() && !b_done.get());

    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    assert!(render::shows_on(&g.f.monitor));
    // Shown: desk 2's window gets its frame callback; the active desk's is the renderer's.
    render::send_frame_callbacks(&g.f.monitor, 2000);
    g.f.roundtrip();
    assert!(b_done.get());
    assert!(!a_done.get());
    // The scene of the work area and its output.
    let scene = render::scene_for(&g.f.monitor).expect("a scene while it shows");
    assert_eq!(scene.output, OUTPUT);
    assert_eq!(scene.work_area, Rect::new(0.0, 0.0, 1920.0, 1080.0));
    assert!(!scene.primitives.is_empty());
}

// ---------------------------------------------------------------------------
// The input route
// ---------------------------------------------------------------------------

#[test]
fn presses_over_the_overview_reach_no_client() {
    let g = Glue::new("og-route");
    let (a, sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    g.move_mouse(Vector2D::new(960.0, 540.0));
    g.f.take_log();
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    g.f.take_log();
    // Over the overview: no pointer events, no buttons, no scrolling for the window beneath.
    g.move_mouse(Vector2D::new(980.0, 560.0));
    g.f.devices.send(&g.mouse, &[(EV_KEY, BTN_RIGHT, 1)]);
    g.f.devices
        .send_settled(&g.mouse, &[(EV_KEY, BTN_RIGHT, 0)]);
    g.f.devices.send(
        &g.mouse,
        &[(EV_REL, REL_WHEEL, -1), (EV_REL, REL_WHEEL_HI_RES, -120)],
    );
    let log = g.f.take_log();
    assert!(
        !log.iter().any(|e| matches!(
            e,
            SeatEvent::PointerButton { .. }
                | SeatEvent::PointerMotion { .. }
                | SeatEvent::PointerAxis { .. }
                | SeatEvent::PointerEnter { .. }
        )),
        "{log:?}"
    );
    assert!(g.overview(|o| o.open));
    let _ = sa;
}

#[test]
fn a_touch_in_the_overview_never_becomes_the_long_press_right_click() {
    let g = Glue::with_options(
        "og-touch",
        &[
            (
                "input:touchdevice:long_press_right_click",
                ConfigData::Int(1),
            ),
            ("input:touchdevice:long_press_time", ConfigData::Int(100)),
        ],
    );
    let touch =
        g.f.devices
            .add(&InputDeviceSpec::touchscreen("og touch screen"));
    let (_a, _sa) = g.window("alpha");
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    g.f.take_log();
    // A finger resting on the background (the top-left corner of the work area): past the long press time no right
    // click reaches anyone, and its lift returns to the desk (a tap on the background).
    g.f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_X, 5),
            (EV_ABS, ABS_Y, 5),
            (EV_KEY, BTN_TOUCH, 1),
        ],
    );
    g.f.run_for(300);
    let log = g.f.take_log();
    assert!(
        !log.iter().any(|e| matches!(
            e,
            SeatEvent::PointerButton { .. } | SeatEvent::TouchDown { .. }
        )),
        "{log:?}"
    );
    g.f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    let log = g.f.take_log();
    assert!(
        !log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

#[test]
fn key_bindings_run_before_the_overview() {
    use hyperwm_compositor::keybinds::bind::{Bind, BindResult, ExtraBindArgs};
    use hyperwm_compositor::keybinds::manager::mgr as keybind_mgr;
    let g = Glue::new("og-binds");
    let (_a, _sa) = g.window("alpha");
    let fired = Rc::new(Cell::new(0u32));
    let count = fired.clone();
    let bind = Bind::make(
        vec!["E".to_string()],
        0,
        Some(Rc::new(move || {
            count.set(count.get() + 1);
            registry().dispatch("overview", "close");
            BindResult::default()
        })),
        ExtraBindArgs::default(),
    )
    .expect("a valid bind");
    let bind = keybind_mgr().pin().add_bind(bind);
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    assert!(overview_input::holds_keyboard());
    // The bound key fires its bind although the overview holds the keyboard.
    g.key(KEY_E);
    assert_eq!(fired.get(), 1);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    keybind_mgr().pin().remove_bind(&bind);
}

// ---------------------------------------------------------------------------
// The review of the compositor's glue (unit review-overview-compositor): every test below fails without the fix it
// names and keeps it in place.
// ---------------------------------------------------------------------------

/// The embedding's rectangle (the overview's `Rect` is imported above).
fn embed_rect(x: f64, y: f64, width: f64, height: f64) -> hyperwm_embed::geometry::Rect {
    hyperwm_embed::geometry::Rect {
        x,
        y,
        width,
        height,
    }
}

/// A shell element on the panel layer that can take the keyboard focus (element 2), committed on the monitor.
fn commit_focusable_element(log: &SharedLog, f: &Fixture) {
    use hyperwm_embed::ElementId;
    use hyperwm_embed::scene::{Element, InputRegion, SceneCommit, SceneLayer};
    let mut field = Element::new(
        ElementId(2),
        SceneLayer::Panel,
        embed_rect(0.0, 0.0, 400.0, 40.0),
    );
    field.input = InputRegion::Rects(vec![embed_rect(0.0, 0.0, 400.0, 40.0)]);
    log.borrow()
        .host()
        .commit_scene(SceneCommit::new(OutputId(f.monitor.id.get()), vec![field]))
        .expect("committed");
}

#[test]
fn a_button_held_over_the_overview_across_a_lock_leaves_no_client_button_down() {
    // Fix: a release is matched with its press whether the session is locked or the overview is on; a stale entry
    // swallowed the release of a later click on a client.
    let g = Glue::new("og-review-lock-button");
    let (a, sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    g.move_mouse(Vector2D::new(960.0, 540.0));
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    g.move_mouse(Vector2D::new(980.0, 560.0));
    // The right button goes down over the overview (kept from clients), the session locks, it comes up.
    g.f.devices.send(&g.mouse, &[(EV_KEY, BTN_RIGHT, 1)]);
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    g.f.devices
        .send_settled(&g.mouse, &[(EV_KEY, BTN_RIGHT, 0)]);
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    g.move_mouse(Vector2D::new(940.0, 520.0));
    g.f.take_log();
    // A right click on the window: the window sees its press and its release.
    g.f.devices.send(&g.mouse, &[(EV_KEY, BTN_RIGHT, 1)]);
    g.f.devices
        .send_settled(&g.mouse, &[(EV_KEY, BTN_RIGHT, 0)]);
    let log = g.f.take_log();
    let right = u32::from(BTN_RIGHT);
    assert!(
        log.contains(&SeatEvent::PointerButton {
            button: right,
            pressed: true
        }),
        "{log:?}"
    );
    assert!(
        log.contains(&SeatEvent::PointerButton {
            button: right,
            pressed: false
        }),
        "{log:?}"
    );
    let _ = sa;
}

#[test]
fn a_finger_on_the_overview_across_a_lock_never_reaches_the_lock_screen_or_a_client() {
    // Fix: the press the overview had when the session locked stays its own (cancelled in the overview), so the
    // motions and the lift of that finger are kept from everyone, as its down was.
    let g = Glue::new("og-review-lock-touch");
    let (_a, _sa) = g.window("alpha");
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    let monitor = g.f.monitor.clone();
    assert!(overview_input::touch_down(
        0,
        Vector2D::new(8.0, 8.0),
        &monitor
    ));
    assert!(overview_input::touch_motion(0, Vector2D::new(12.0, 12.0)));
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(!g.overview(|o| o.open));
    // The finger is still the overview's after the lock: its motion and its lift are kept.
    assert!(overview_input::touch_motion(0, Vector2D::new(14.0, 14.0)));
    assert!(overview_input::touch_up(0));
    // A new finger while locked is the lock screen's.
    assert!(!overview_input::touch_down(
        1,
        Vector2D::new(8.0, 8.0),
        &monitor
    ));
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

#[test]
fn a_cancelled_first_finger_keeps_the_further_fingers_from_clients() {
    // Fix: one point's cancel ends the overview's press only; the further fingers it kept from clients stay kept.
    let g = Glue::new("og-review-touch-cancel");
    let (_a, _sa) = g.window("alpha");
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    let monitor = g.f.monitor.clone();
    assert!(overview_input::touch_down(
        0,
        Vector2D::new(8.0, 8.0),
        &monitor
    ));
    assert!(overview_input::touch_down(
        1,
        Vector2D::new(30.0, 8.0),
        &monitor
    ));
    overview_input::touch_cancelled(0);
    assert!(overview_input::touch_motion(1, Vector2D::new(40.0, 8.0)));
    assert!(overview_input::touch_up(1));
}

#[test]
fn the_shell_s_keyboard_focus_given_back_while_the_overview_is_open_waits_for_it() {
    // Fix: a shell element that lets the keyboard go while the overview holds it hands its surface to the overview,
    // which returns it once it lets go; no client has the keyboard while the overview is open.
    let g = Glue::new("og-review-shell-focus");
    let (a, sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    let log = shell();
    commit_focusable_element(&log, &g.f);
    let host = log.borrow().host();
    // The shell's field had the keyboard when the overview opened.
    host.set_keyboard_focus(Some(hyperwm_embed::ElementId(2)))
        .expect("the field takes the keyboard");
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    assert!(overview_input::holds_keyboard());
    g.f.take_log();
    host.set_keyboard_focus(None).expect("the field lets it go");
    let seat = g.f.take_log();
    assert!(
        !seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
    // The field takes it again and lets it go again while the overview is open: still no client.
    host.set_keyboard_focus(Some(hyperwm_embed::ElementId(2)))
        .expect("the field takes the keyboard");
    host.set_keyboard_focus(None).expect("the field lets it go");
    let seat = g.f.take_log();
    assert!(
        !seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
    g.key(KEY_TAB);
    assert!(keys(&g.f.take_log()).is_empty());
    // Escape returns to the desk: the window that had the keyboard before the field has it again.
    g.key(KEY_ESC);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    let seat = g.f.take_log();
    assert!(
        seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
    g.key(KEY_B);
    assert_eq!(
        keys(&g.f.take_log()),
        vec![(u32::from(KEY_B), true), (u32::from(KEY_B), false)]
    );
}

#[test]
fn a_layer_surface_that_takes_the_keyboard_over_the_overview_gets_the_keys() {
    // Fix: a layer surface above the windows that the compositor gives the keyboard while the overview holds it (an
    // exclusive one that maps, as a launcher) gets the keys, as over the shell's overview layer; once it is gone
    // the overview has them again.
    let g = Glue::new("og-review-layer-keys");
    let (a, sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    g.f.take_log();
    let layer = g.f.layer(2, (200, 100), TOP | LEFT, 1);
    let seat = g.f.take_log();
    assert!(
        seat.contains(&SeatEvent::KeyboardEnter {
            surface: layer.surf.id()
        }),
        "{seat:?}"
    );
    // Adapted by the architect of the fleet Overview 2: Escape (the overview goes back to the desk when it sees it)
    // in place of Tab and the carousel's focus ring.
    g.key(KEY_ESC);
    assert_eq!(
        keys(&g.f.take_log()),
        vec![(u32::from(KEY_ESC), true), (u32::from(KEY_ESC), false)]
    );
    assert!(g.overview(|o| o.open), "the overview did not see Escape");
    layer.layer_surface.send_destroy();
    g.f.roundtrip();
    g.f.run_for(30);
    g.f.take_log();
    g.key(KEY_ESC);
    let seat = g.f.take_log();
    assert!(keys(&seat).is_empty(), "{seat:?}");
    assert!(
        !seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
    assert!(!g.overview(|o| o.open), "the overview saw Escape");
}

#[test]
fn a_window_moved_away_while_the_overview_was_open_does_not_get_the_keyboard_back() {
    // Fix: the keyboard returns to the surface that had it only while that is still a target the compositor would
    // focus: a window that went to a desk out of sight meanwhile (a key binding's `movetoworkspacesilent`; the
    // overview's own moves hand the keyboard back through its 120 ms timer) is not, as the shell's overview layer
    // letting go of the keyboard did not refocus a window on a hidden workspace.
    let g = Glue::new("og-review-moved-focus");
    let (a, sa) = g.window_on("alpha", 1);
    let (_b, sb) = g.window_on("beta", 2);
    config_actions::focus(a.clone()).expect("focus alpha");
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    config_actions::move_to_workspace_str("2", true, Some(a.clone())).expect("moved to 2");
    g.f.run_for(50);
    assert_eq!(workspace_id(&a.workspace.get()).0, 2);
    assert_eq!(active_workspace(&g.f), 1);
    g.f.take_log();
    // Escape returns to desk 1, which is empty now.
    g.key(KEY_ESC);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    assert_eq!(active_workspace(&g.f), 1);
    let seat = g.f.take_log();
    assert!(
        !seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
    assert!(
        !seat.contains(&SeatEvent::KeyboardEnter { surface: sb.id() }),
        "{seat:?}"
    );
    g.key(KEY_B);
    let seat = g.f.take_log();
    assert!(keys(&seat).is_empty(), "{seat:?}");
}

#[test]
fn styles_and_overlay_flags_go_with_the_shell_at_once() {
    // Fix: the shell going away (a stop or a restart) clears its styles and overlay flags and the overview reads
    // its model again at once, not at the next input.
    let g = Glue::with_options("og-review-shell-gone", &decoration_options());
    let log = shell();
    let host = log.borrow().host();
    host.set_output_style(OutputId(0), Some(OutputStyle::new(2.0, 36.0, true)))
        .expect("a style");
    host.set_shell_overlay(OutputId(0), true)
        .expect("an overlay");
    g.f.run_for(30);
    assert_eq!(g.overview(|o| o.profile.px_per_dp), 2.0);
    assert!(g.overview(|o| o.shell_overlay_open));
    hyperwm_compositor::embed::registration::stop_shell();
    g.f.run_for(30);
    assert_eq!(g.overview(|o| o.profile.px_per_dp), 1.0);
    assert_eq!(g.overview(|o| o.profile.frame_radius), 24.0);
    assert!(!g.overview(|o| o.profile.touch_first));
    assert!(!g.overview(|o| o.shell_overlay_open));
}

#[test]
fn a_finger_from_the_edge_in_the_overview_does_not_swipe_workspaces() {
    // Fix: the edges' workspace swipe does not take a touch that begins in the overview, as the workspace swipe does
    // not begin over a layer surface above the windows (the shell's overview was one).
    let g = Glue::with_options(
        "og-review-edge-swipe",
        &[
            ("gestures:workspace_swipe_touch", ConfigData::Int(1)),
            (
                "general:gaps_out",
                ConfigData::CssGap(CssGapData {
                    top: 20,
                    right: 20,
                    bottom: 20,
                    left: 20,
                }),
            ),
            ("general:border_size", ConfigData::Int(2)),
        ],
    );
    let touch =
        g.f.devices
            .add(&InputDeviceSpec::touchscreen("og review edge touch screen"));
    let (_a, _sa) = g.window_on("alpha", 1);
    let (_b, _sb) = g.window_on("beta", 2);
    assert_eq!(active_workspace(&g.f), 1);
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    // From the right edge (within gaps_out + border_size) to the left, past the swipe's cancel ratio.
    g.f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_X, 998),
            (EV_ABS, ABS_Y, 250),
            (EV_KEY, BTN_TOUCH, 1),
        ],
    );
    let mut x = 998;
    while x > 300 {
        x -= 20;
        g.f.devices.send(&touch, &[(EV_ABS, ABS_X, x)]);
        g.f.run_for(8);
    }
    assert!(
        !hyperwm_compositor::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe()
            .pin()
            .is_gesture_in_progress()
    );
    g.f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);
    g.f.run_for(SETTLE_MS);
    assert_eq!(active_workspace(&g.f), 1);
    assert!(g.overview(|o| o.open));
}

#[test]
fn an_unnumbered_workspace_that_is_gone_is_no_relative_switch() {
    // Fix: an id that is no number (the embedding's id of a named workspace) that no workspace has any more makes
    // the call do nothing; as a string it was a relative workspace ("-1" is the previous one).
    use hyperwm_compositor::embed::model::SYNTHETIC_WORKSPACE_ID_BASE;
    use hyperwm_compositor::overview::actions;
    use hyperwm_overview::effects::Action;
    let g = Glue::new("og-review-unnumbered");
    let (_a, _sa) = g.window_on("alpha", 1);
    let (_b, _sb) = g.window_on("beta", 2);
    let (c, _sc) = g.window_on("gamma", 3);
    config_actions::change_workspace_str("3").expect("workspace 3");
    assert_eq!(active_workspace(&g.f), 3);
    for id in [-1, SYNTHETIC_WORKSPACE_ID_BASE - 1000] {
        actions::run(&Action::FocusWorkspace(id));
        assert_eq!(active_workspace(&g.f), 3, "focus {id}");
        actions::run(&Action::MoveWindow {
            address: address_of(&c),
            workspace: id,
        });
        assert_eq!(workspace_id(&c.workspace.get()).0, 3, "move to {id}");
    }
}

#[test]
fn a_pointer_refocus_gives_no_client_beneath_the_overview_the_pointer() {
    // Fix: the input manager's pointer-only refocus (after a layer surface maps, a pointer constraint ends) asks the
    // overview as a motion does; it gave the window beneath the overview the pointer.
    let g = Glue::new("og-review-pointer-refocus");
    let (a, sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    g.move_mouse(Vector2D::new(960.0, 540.0));
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    g.move_mouse(Vector2D::new(980.0, 560.0));
    g.f.take_log();
    G_INPUT_MANAGER.pin().refocus_pointer();
    let seat = g.f.take_log();
    assert!(
        !seat.iter().any(|e| matches!(
            e,
            SeatEvent::PointerEnter { .. } | SeatEvent::PointerMotion { .. }
        )),
        "{seat:?}"
    );
    let _ = sa;
}

#[test]
fn the_renderer_gets_nothing_of_the_overview_while_locked() {
    // Fix: the lock screen comes first for the renderer too: while locked the overview neither replaces the
    // workspace nor sends frame callbacks, also while it still fades out.
    let g = Glue::new("og-review-render-lock");
    let (_a, _sa) = g.window_on("alpha", 1);
    let (_b, sb) = g.window_on("beta", 2);
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    assert!(render::shows_on(&g.f.monitor));
    let flag = Rc::new(Cell::new(false));
    let callback = CcWlCallback::new(sb.surface.send_frame().expect("frame"));
    let d = flag.clone();
    callback.set_done(move |_, _| d.set(true));
    sb.surface.send_commit();
    g.f.roundtrip();
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(g.shows(), "the overview fades out");
    assert!(!render::shows_on(&g.f.monitor));
    assert!(render::scene_for(&g.f.monitor).is_none());
    assert!(render::card_for(&g.f.monitor).is_none());
    render::send_frame_callbacks(&g.f.monitor, 3000);
    g.f.roundtrip();
    assert!(!flag.get());
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

#[test]
fn notices_for_an_output_that_is_gone_send_the_shell_nothing() {
    // Fix: the embedding's events name outputs that exist; a notice of an output that went away is dropped.
    use hyperwm_compositor::overview::actions;
    use hyperwm_overview::effects::Notice;
    let g = Glue::new("og-review-gone-output");
    let log = shell();
    actions::notify(&Notice::Opened {
        output: "GONE-1".to_string(),
    });
    assert!(overview_events(&log).is_empty());
    actions::notify(&Notice::Opened {
        output: OUTPUT.to_string(),
    });
    assert_eq!(
        overview_events(&log),
        vec![(OutputId(g.f.monitor.id.get()), OverviewState::Opened)]
    );
}

/// A second 1920x1080 monitor, TEST-2, right of the fixture's, showing workspace 5.
fn second_monitor(g: &Glue) -> hyperwm_compositor::desktop::desktop_types::MonitorSp {
    use hyperwm_compositor::state::workspace::state::state;
    use hyperwm_compositor::state::workspace::target::Target;
    use hyperwm_compositor::workspace::abstract_workspace::{
        WorkspaceId, WorkspaceNumberedId, WorkspaceType,
    };
    let second = add_monitor(
        "TEST-2",
        1,
        Vector2D::new(1920.0, 0.0),
        &g.f.devices.backend,
    );
    if !second.active_workspace.get().valid() {
        let target = Target {
            id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(5))),
            address: "5".to_string(),
            display_name: "5".to_string(),
            type_: WorkspaceType::Normal,
        };
        let ws = state().create(&target, second.clone(), true);
        ws.set_visible(true);
        second.active_workspace.set(ws);
    }
    second
}

#[test]
fn after_a_hand_back_on_one_output_closing_on_another_gives_the_keyboard_back() {
    // Fix: a hand-back is pending only while its overview shows or its 120 ms timer runs; the `OnDemand` mode an
    // overview keeps until it opens again held the keyboard back for good after a launch on another output.
    let g = Glue::new("og-review-two-outputs");
    let _second = second_monitor(&g);
    let (a, sa) = g.window_on("alpha", 1);
    let (_b, _sb) = g.window_on("beta", 2);
    // The running desk's selected window launched on TEST-1 with Return (adapted by the architect of the fleet
    // Overview 2 from a click on desk 2's tile): alpha gets the keyboard after the hand-back.
    g.dispatch(&format!("open {OUTPUT}"));
    g.f.run_for(SETTLE_MS);
    g.key(KEY_ENTER);
    g.f.run_for(SETTLE_MS);
    assert_eq!(active_workspace(&g.f), 1);
    assert_eq!(
        hyperwm_compositor::desktop::state::focus_state::focus_state().window(),
        a
    );
    g.f.take_log();
    // The overview on TEST-2 takes the keyboard from alpha and gives it back when Escape closes it.
    g.dispatch("open TEST-2");
    g.f.run_for(SETTLE_MS);
    assert!(overview_input::holds_keyboard());
    assert!(
        g.f.take_log()
            .contains(&SeatEvent::KeyboardLeave { surface: sa.id() })
    );
    g.key(KEY_ESC);
    g.f.run_for(SETTLE_MS);
    assert!(!G_OVERVIEW_MANAGER.pin().shows("TEST-2"));
    let seat = g.f.take_log();
    assert!(
        seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
}

#[test]
fn the_work_area_follows_the_reserved_areas_while_the_overview_is_open() {
    // Fix: arranging a monitor's reserved areas again (a layer surface's exclusive zone, the shell's reserved areas)
    // has the overview read its work area at once, not at the next input.
    let g = Glue::new("og-review-work-area");
    let (_a, _sa) = g.window("alpha");
    let log = shell();
    let host = log.borrow().host();
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    assert_eq!(
        g.overview(|o| o.profile.work_area),
        Rect::new(0.0, 0.0, 1920.0, 1080.0)
    );
    host.set_reserved_area(
        OutputId(g.f.monitor.id.get()),
        hyperwm_embed::geometry::Edges {
            top: 30,
            right: 0,
            bottom: 48,
            left: 0,
        },
    )
    .expect("reserved");
    g.f.run_for(30);
    assert_eq!(
        g.overview(|o| o.profile.work_area),
        Rect::new(0.0, 30.0, 1920.0, 1002.0)
    );
}

#[test]
fn the_overview_is_offered_the_pointer_before_the_shell() {
    // The route's order (docs/OVERVIEW.md section 4): the overview in its work area before the shell's elements, so
    // a shell that would keep every press is not offered a click in the overview, and the overview acts on it.
    let g = Glue::new("og-review-order");
    let (_a, _sa) = g.window_on("alpha", 1);
    let (_b, _sb) = g.window_on("beta", 2);
    let log = new_log();
    start_shell(
        factory(
            &log,
            Hooks {
                on_input: Some(Box::new(|_, _, _| hyperwm_embed::InputDisposition::Consume)),
                ..Default::default()
            },
        ),
        default_policy(),
    );
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    // Adapted by the architect of the fleet Overview 2: a click at the work area's centre (the selected cover, which
    // launches; the background before the covers are drawn, which goes back) in place of a click on desk 2's tile;
    // either way the overview closes.
    let at = g.work_area_centre();
    g.move_mouse(at);
    log.borrow_mut().inputs.clear();
    g.press();
    g.release();
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    assert!(
        !log.borrow()
            .inputs_of(0)
            .iter()
            .any(|e| matches!(e, hyperwm_embed::InputEvent::PointerButton { .. })),
        "the shell was offered the overview's click"
    );
    hyperwm_compositor::embed::registration::stop_shell();
}

#[test]
fn the_monitor_focus_follows_the_pointer_and_a_touch_onto_the_overview() {
    // Fix: the pointer moving onto the overview of another monitor, a click or a touch there focuses that monitor, as
    // the input manager does before it looks at what is under them (`misc:mouse_move_focuses_monitor`, a click's
    // refocus, `on_touch_down`); the overview took the motion before that. The dispatcher without an output then means
    // the monitor under the pointer.
    use hyperwm_compositor::desktop::state::focus_state::focus_state;
    let g = Glue::new("og-review-monitor-focus");
    let second = second_monitor(&g);
    let (_a, _sa) = g.window("alpha");
    g.move_mouse(Vector2D::new(960.0, 540.0));
    assert!(focus_state().monitor() == g.f.monitor);
    g.dispatch("open TEST-2");
    g.f.run_for(SETTLE_MS);
    assert!(G_OVERVIEW_MANAGER.pin().shows("TEST-2"));
    assert!(focus_state().monitor() == g.f.monitor);
    // Onto TEST-2's overview.
    g.move_mouse(Vector2D::new(1920.0 + 600.0, 540.0));
    assert!(
        focus_state().monitor() == second,
        "the monitor under the pointer has the focus"
    );
    // `overview toggle` closes the overview there rather than opening one on TEST-1.
    g.dispatch("toggle");
    g.f.run_for(SETTLE_MS);
    assert!(!G_OVERVIEW_MANAGER.pin().shows("TEST-2"));
    assert!(!g.shows());
    // A touch on TEST-1's overview focuses TEST-1, as a touch down does.
    g.dispatch(&format!("open {OUTPUT}"));
    g.f.run_for(SETTLE_MS);
    assert!(g.shows());
    focus_state().raw_monitor_focus(second.clone());
    assert!(overview_input::touch_down(
        0,
        Vector2D::new(8.0, 8.0),
        &g.f.monitor
    ));
    assert!(focus_state().monitor() == g.f.monitor);
    assert!(overview_input::touch_up(0));
}

#[test]
fn a_button_held_over_the_overview_while_it_is_turned_off_leaves_no_client_button_down() {
    // Fix: the same pairing when `desktop:overview` turns off between a press and its release.
    let g = Glue::new("og-review-off-button");
    let (a, _sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    g.move_mouse(Vector2D::new(960.0, 540.0));
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    g.move_mouse(Vector2D::new(980.0, 560.0));
    g.f.devices.send(&g.mouse, &[(EV_KEY, BTN_RIGHT, 1)]);
    let set = |on: bool| {
        config_mgr()
            .slots
            .get("desktop:overview")
            .expect("a served option")
            .set_data(ConfigData::Bool(on));
        bus().events.config.reloaded.emit(());
    };
    set(false);
    g.f.devices
        .send_settled(&g.mouse, &[(EV_KEY, BTN_RIGHT, 0)]);
    g.f.run_for(SETTLE_MS);
    set(true);
    g.f.run_for(30);
    assert!(!g.shows());
    g.move_mouse(Vector2D::new(940.0, 520.0));
    g.f.take_log();
    g.f.devices.send(&g.mouse, &[(EV_KEY, BTN_RIGHT, 1)]);
    g.f.devices
        .send_settled(&g.mouse, &[(EV_KEY, BTN_RIGHT, 0)]);
    let log = g.f.take_log();
    let right = u32::from(BTN_RIGHT);
    assert!(
        log.contains(&SeatEvent::PointerButton {
            button: right,
            pressed: true
        }),
        "{log:?}"
    );
    assert!(
        log.contains(&SeatEvent::PointerButton {
            button: right,
            pressed: false
        }),
        "{log:?}"
    );
}

#[test]
fn a_shell_element_that_took_the_keyboard_while_the_overview_was_open_keeps_it() {
    // Fix: when the overview lets go while a shell element has the keyboard, the element keeps it (no client gets
    // the keyboard while a shell element has it) and returns the surface the overview had taken it from.
    let g = Glue::new("og-review-element-keeps");
    let (a, sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    let log = shell();
    commit_focusable_element(&log, &g.f);
    let host = log.borrow().host();
    g.dispatch("open");
    g.f.run_for(SETTLE_MS);
    host.set_keyboard_focus(Some(hyperwm_embed::ElementId(2)))
        .expect("the field takes the keyboard");
    g.f.take_log();
    g.dispatch("close");
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    let seat = g.f.take_log();
    assert!(
        !seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
    host.set_keyboard_focus(None).expect("the field lets it go");
    let seat = g.f.take_log();
    assert!(
        seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
}

// ---------------------------------------------------------------------------
// The redesign (docs/OVERVIEW.md section 13): the window order from the layouts, the menu's silent move, "New
// desktop", the close button, the two wheel axes, the keys with Shift, Return and the background policy. Written by
// overview2-glue (section 14.6).
// ---------------------------------------------------------------------------

/// A layout for `general:layout`.
fn layout(name: &str) -> (&'static str, ConfigData) {
    ("general:layout", ConfigData::String(name.to_string()))
}

/// The tiled layouts' window order of workspace `id` as the model adapter reads it.
fn order_of(id: i64) -> Option<Vec<String>> {
    overview_model::window_order().get(&id).cloned()
}

fn addresses(windows: &[&WindowSp]) -> Vec<String> {
    windows.iter().map(|w| address_of(w)).collect()
}

#[test]
fn scrolling_gives_its_columns_left_to_right_and_top_to_bottom_within_a_column() {
    let g = Glue::with_options("og2-order-scrolling", &[layout("scrolling")]);
    // Mapping focuses a window, and scrolling opens a new window in a new column right of the focused one
    // (the scrolling algorithm's new-target handling): three windows mapped in turn stand in three columns, a, b, c.
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    let (c, _sc) = g.window("gamma");
    assert_eq!(order_of(1), Some(addresses(&[&a, &b, &c])));

    // c moved left joins b's column (`move_target_in_direction` into the column on its left): the columns are a and
    // (b, c), and within that column the windows go top to bottom by their layout boxes.
    let space = a.workspace.get().space();
    space
        .algorithm()
        .move_target_in_direction(c.layout_target(), Direction::Left, false);
    let (top, bottom) = if b.layout_target().position().y <= c.layout_target().position().y {
        (&b, &c)
    } else {
        (&c, &b)
    };
    assert!(
        (b.layout_target().position().x - c.layout_target().position().x).abs() < 0.5,
        "b and c share a column"
    );
    assert_eq!(order_of(1), Some(addresses(&[&a, top, bottom])));

    // The order reaches the overview's model.
    G_OVERVIEW_MANAGER.pin().refresh_model();
    assert_eq!(
        g.overview(|o| o.window_order.get(&1).cloned()),
        Some(addresses(&[&a, top, bottom]))
    );
}

#[test]
fn a_reversed_scrolling_direction_orders_the_columns_as_they_stand_on_screen() {
    // `scrolling:direction left` lays the tape out from the right (`ScrollTapeController::calculateStripBox` flips
    // the primary axis): the columns a, b, c stand c, b, a from left to right.
    let g = Glue::with_options(
        "og2-order-scrolling-left",
        &[
            layout("scrolling"),
            (
                "scrolling:direction",
                ConfigData::String("left".to_string()),
            ),
        ],
    );
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    let (c, _sc) = g.window("gamma");
    assert_eq!(order_of(1), Some(addresses(&[&c, &b, &a])));
}

#[test]
fn monocle_gives_its_cycle_order() {
    // Monocle appends every new target to its list (the monocle algorithm's new-target handling), and `cyclenext` walks that
    // list; swapping two targets swaps their places in it (`swap_targets`).
    let g = Glue::with_options("og2-order-monocle", &[layout("monocle")]);
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    let (c, _sc) = g.window("gamma");
    assert_eq!(order_of(1), Some(addresses(&[&a, &b, &c])));
    let algorithm = a.workspace.get().space().algorithm();
    algorithm.swap_targets(a.layout_target(), c.layout_target());
    assert_eq!(order_of(1), Some(addresses(&[&c, &b, &a])));
    G_OVERVIEW_MANAGER.pin().refresh_model();
    assert_eq!(
        g.overview(|o| o.window_order.get(&1).cloned()),
        Some(addresses(&[&c, &b, &a]))
    );
}

#[test]
fn dwindle_and_master_give_no_order() {
    // Dwindle and master keep no order of their own (docs/OVERVIEW.md section 13.2 item 3): their rows order the
    // windows by position, and the model has no entry for their workspaces.
    // Review fix (unit review-overview2-compositor): each compositor on a thread of its own, as each test has one; a
    // second compositor on the test's thread registers no windows, so the master half checked an empty desktop.
    for (name, algo) in [
        ("og2-order-dwindle", "dwindle"),
        ("og2-order-master", "master"),
    ] {
        std::thread::spawn(move || {
            let g = Glue::with_options(name, &[layout(algo)]);
            let (a, _sa) = g.window("alpha");
            let (b, _sb) = g.window("beta");
            assert_eq!(order_of(1), None, "{algo}");
            let model = overview_model::snapshot();
            let windows: Vec<&str> = model.windows.iter().map(|w| w.address.as_str()).collect();
            assert_eq!(
                windows,
                [address_of(&a), address_of(&b)],
                "{algo}: both windows"
            );
            assert!(!model.window_order.contains_key(&1), "{algo}");
        })
        .join()
        .expect("the layout's compositor");
    }
}

/// The desk id of the overview's selected row (`None` for the add-desk row).
fn selected_desk(g: &Glue) -> Option<i64> {
    g.overview(|o| o.desk_at(o.selected_row()).map(|desk| desk.desk.id))
}

fn selected_window(g: &Glue) -> Option<String> {
    g.overview(|o| o.selected_window())
}

fn workspace_of(window: &WindowSp) -> i64 {
    workspace_id(&window.workspace.get()).0
}

/// A workspace with the number `id` exists.
fn workspace_exists(id: i64) -> bool {
    hyperwm_compositor::state::workspace::state::state()
        .workspaces_copy()
        .iter()
        .any(|ws| ws.valid() && workspace_id(ws).0 == id)
}

impl Glue {
    /// Presses `code` with Shift held.
    fn shift_key(&self, code: u16) {
        self.f
            .devices
            .send(&self.keyboard, &[(EV_KEY, KEY_LEFTSHIFT, 1)]);
        self.key(code);
        self.f
            .devices
            .send(&self.keyboard, &[(EV_KEY, KEY_LEFTSHIFT, 0)]);
    }

    /// One notch of the vertical wheel: `down` towards the user (libinput's value120 +120, evdev's wheel -1).
    fn wheel(&self, down: bool) {
        let (detent, v120) = if down { (-1, -120) } else { (1, 120) };
        self.f.devices.send(
            &self.mouse,
            &[
                (EV_REL, REL_WHEEL, detent),
                (EV_REL, REL_WHEEL_HI_RES, v120),
            ],
        );
    }

    /// One notch of the horizontal wheel (a tilt): `right` (evdev's +1, value120 +120).
    fn hwheel(&self, right: bool) {
        let (detent, v120) = if right { (1, 120) } else { (-1, -120) };
        self.f.devices.send(
            &self.mouse,
            &[
                (EV_REL, REL_HWHEEL, detent),
                (EV_REL, REL_HWHEEL_HI_RES, v120),
            ],
        );
    }

    /// Opens the overview by the dispatcher and lets it settle into Open.
    fn open_settled(&self) {
        self.dispatch("open");
        self.f.run_for(SETTLE_MS);
        assert_eq!(self.overview(|o| o.phase), Phase::Open);
    }
}

#[test]
fn the_menu_s_move_keeps_the_focused_workspace_and_the_overview_s_row() {
    // docs/OVERVIEW.md sections 13.1 item 5 and 13.2 items 2 and 7: the Menu key opens the selected window's menu,
    // Return on "Move to desktop" opens the desks, Return on desk 2 moves the window there silently; the overview
    // stays on the row the window left, and the desktop's focused workspace does not change.
    let g = Glue::with_options("og2-menu-move", &[layout("scrolling")]);
    let (a, _sa) = g.window_on("alpha", 1);
    let (b, _sb) = g.window_on("beta", 1);
    let (_c, _sc) = g.window_on("gamma", 2);
    config_actions::focus(b.clone()).expect("focus beta");
    g.open_settled();
    // On opening, the running desk's row with its focused window is selected (section 13.2 item 3).
    assert_eq!(selected_desk(&g), Some(1));
    assert_eq!(selected_window(&g), Some(address_of(&b)));

    g.key(KEY_COMPOSE);
    g.f.run_for(50);
    assert_eq!(g.overview(|o| o.menu.level), MenuLevel::Main);
    assert_eq!(g.overview(|o| o.menu.address.clone()), address_of(&b));
    assert_eq!(
        g.overview(|o| o.menu_entries()),
        vec![
            MenuEntry::MoveToDesktop,
            MenuEntry::Fullscreen,
            MenuEntry::Kill
        ]
    );
    g.key(KEY_ENTER);
    g.f.run_for(50);
    // The monitor's desks other than the window's, then "New desktop" (section 13.2 item 2): desk 2 first.
    let entries = g.overview(|o| o.menu_entries());
    assert!(
        matches!(entries.first(), Some(MenuEntry::Desk { label, .. }) if label == "Desktop 2"),
        "{entries:?}"
    );
    assert_eq!(entries.last(), Some(&MenuEntry::NewDesktop));
    assert_eq!(g.overview(|o| o.menu.focus), 0);
    g.f.take_log();
    g.key(KEY_ENTER);
    g.f.run_for(SETTLE_MS);

    assert_eq!(workspace_of(&b), 2, "beta moved to desk 2");
    // No client got the keyboard: the silent move's refocus waits for the overview to let go (strengthened by the
    // review, unit review-overview2-compositor).
    let seat = g.f.take_log();
    assert!(
        !seat
            .iter()
            .any(|e| matches!(e, SeatEvent::KeyboardEnter { .. })),
        "{seat:?}"
    );
    assert_eq!(active_workspace(&g.f), 1, "the focused workspace stays");
    assert_eq!(
        workspace_id(
            &hyperwm_compositor::desktop::state::focus_state::focus_state()
                .monitor()
                .active_workspace
                .get()
        )
        .0,
        1
    );
    assert!(g.overview(|o| o.open));
    assert_eq!(g.overview(|o| o.phase), Phase::Open);
    assert!(!g.overview(|o| o.menu.open()));
    // The overview stays on the row the window left, which selects its neighbour (beta was last: alpha).
    assert_eq!(selected_desk(&g), Some(1));
    assert_eq!(selected_window(&g), Some(address_of(&a)));
    assert!(overview_input::holds_keyboard());
}

#[test]
fn new_desktop_makes_a_workspace_and_moves_the_window_there_without_following() {
    // docs/OVERVIEW.md sections 13.2 items 2 and 7 and 14.4.8: Shift+Down from the lowest desk is "New desktop" while
    // the add-desk row shows; "New desktop" in the menu likewise. A number no workspace has makes that workspace
    // (`movetoworkspacesilent`), the window moves there, the focused workspace stays.
    let g = Glue::with_options("og2-new-desktop", &[layout("scrolling")]);
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    config_actions::focus(b.clone()).expect("focus beta");
    assert!(!workspace_exists(2));
    g.open_settled();
    assert_eq!(selected_window(&g), Some(address_of(&b)));

    // Shift reaches the overview with the key: Shift+Down moves the selected window; desk 1 is the lowest desk, so it
    // goes to a new desk. The desk model's number for it: one above the highest desk (`side_desk_id` on the right), 2.
    g.shift_key(KEY_DOWN);
    g.f.run_for(SETTLE_MS);
    assert!(workspace_exists(2), "workspace 2 was made");
    assert_eq!(workspace_of(&b), 2);
    assert_eq!(active_workspace(&g.f), 1);
    assert!(g.overview(|o| o.open));
    assert_eq!(selected_desk(&g), Some(1));
    assert_eq!(selected_window(&g), Some(address_of(&a)));

    // The menu's "New desktop": the desks are 1 and 2, so the new one is 3, one above the highest.
    g.key(KEY_COMPOSE);
    g.f.run_for(50);
    g.key(KEY_ENTER);
    g.f.run_for(50);
    let entries = g.overview(|o| o.menu_entries());
    let new = entries
        .iter()
        .position(|e| *e == MenuEntry::NewDesktop)
        .expect("New desktop");
    for _ in 0..new {
        g.key(KEY_DOWN);
    }
    g.f.run_for(50);
    assert_eq!(g.overview(|o| o.menu.focus), new);
    g.key(KEY_ENTER);
    g.f.run_for(SETTLE_MS);
    assert!(workspace_exists(3), "workspace 3 was made");
    assert_eq!(workspace_of(&a), 3);
    assert_eq!(active_workspace(&g.f), 1);
    assert!(g.overview(|o| o.open));
    assert_eq!(selected_desk(&g), Some(1));
}

#[test]
fn the_close_button_and_delete_send_a_close_request() {
    // docs/OVERVIEW.md sections 13.1 item 6 and 13.2 items 1 and 7: the close button at the selected cover's top-right
    // and Delete request the selected window's close (`closewindow`), never a kill: the window stays mapped until its
    // client closes it.
    let g = Glue::with_options("og2-close", &[layout("scrolling")]);
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    config_actions::focus(b.clone()).expect("focus beta");
    g.open_settled();
    assert_eq!(selected_window(&g), Some(address_of(&b)));
    let closes = |w: &WindowSp| desktop_state_support::backend_of(w).closes.get();

    // The close button, where the overview's chrome puts it (its rect's centre through the cover's transform).
    let at = g.overview(|o| {
        let chrome = o.cover_chrome().expect("the selected cover's chrome");
        assert_eq!(chrome.address, address_of(&b));
        let close = chrome.close;
        let centre = chrome.transform.map(hyperwm_overview::geometry::Point::new(
            close.x + close.width / 2.0,
            close.y + close.height / 2.0,
        ));
        let area = o.area();
        Vector2D::new(
            (o.origin.x + area.x + centre.x).round(),
            (o.origin.y + area.y + centre.y).round(),
        )
    });
    g.click(at);
    g.f.run_for(50);
    assert_eq!(closes(&b), 1, "one close request for beta");
    assert_eq!(closes(&a), 0);
    assert!(b.mapped(), "a request, never a kill");

    // The refused close leaves the cover out of its row for a while (section 14.4.4); its row selects alpha. Delete
    // closes the selected window.
    g.f.run_for(SETTLE_MS);
    assert_eq!(selected_window(&g), Some(address_of(&a)));
    g.key(KEY_DELETE);
    g.f.run_for(50);
    assert_eq!(closes(&a), 1, "one close request for alpha");
    assert!(a.mapped());
    assert!(g.overview(|o| o.open));
}

#[test]
fn both_wheel_axes_and_shift_reach_the_overview() {
    // docs/OVERVIEW.md section 13.2 items 4 and 6: the vertical wheel moves between desks (down to the desk below), the
    // horizontal wheel between the windows (left to the window on the left), and Shift turns the vertical wheel to
    // the windows; the desktop does not change (section 14.5).
    let g = Glue::with_options("og2-wheel", &[layout("scrolling")]);
    let (a, _sa) = g.window_on("alpha", 1);
    let (b, _sb) = g.window_on("beta", 1);
    let (_c, _sc) = g.window_on("gamma", 2);
    config_actions::focus(b.clone()).expect("focus beta");
    g.open_settled();
    g.move_mouse(g.work_area_centre());
    // The desks stand highest number first, a higher index above (section 14.4.1): desk 1 above desk 2.
    assert_eq!(selected_desk(&g), Some(1));

    // Wheel down: the desk below, desk 2. After the 150 ms guard, wheel up: back to desk 1.
    g.wheel(true);
    g.f.run_for(50);
    assert_eq!(selected_desk(&g), Some(2));
    g.f.run_for(200);
    g.wheel(false);
    g.f.run_for(50);
    assert_eq!(selected_desk(&g), Some(1));
    assert_eq!(active_workspace(&g.f), 1);

    // The horizontal wheel to the left: alpha, left of beta (scrolling's columns a, b). The guards are per axis.
    g.hwheel(false);
    g.f.run_for(50);
    assert_eq!(selected_window(&g), Some(address_of(&a)));
    g.f.run_for(200);
    // Shift with the vertical wheel down: the windows' axis, to the right: beta.
    g.f.devices.send(&g.keyboard, &[(EV_KEY, KEY_LEFTSHIFT, 1)]);
    g.wheel(true);
    g.f.devices.send(&g.keyboard, &[(EV_KEY, KEY_LEFTSHIFT, 0)]);
    g.f.run_for(50);
    assert_eq!(selected_window(&g), Some(address_of(&b)));
    assert_eq!(selected_desk(&g), Some(1));
    assert_eq!(active_workspace(&g.f), 1);
    assert!(g.overview(|o| o.open));
}

#[test]
fn the_keys_select_and_return_launches_the_selected_window() {
    // docs/OVERVIEW.md section 13.2 items 4 and 7: Down and Up move between desks, Left and Right between the selected
    // desk's windows, Return launches the selected window: the overview closes onto it and it gets the keyboard after
    // the hand-back.
    let g = Glue::with_options("og2-keys", &[layout("scrolling")]);
    let (a, sa) = g.window_on("alpha", 1);
    let (b, _sb) = g.window_on("beta", 1);
    let (_c, _sc) = g.window_on("gamma", 2);
    config_actions::focus(b.clone()).expect("focus beta");
    g.open_settled();
    assert_eq!(selected_desk(&g), Some(1));
    g.key(KEY_DOWN);
    g.f.run_for(50);
    assert_eq!(selected_desk(&g), Some(2));
    g.key(KEY_UP);
    g.f.run_for(50);
    assert_eq!(selected_desk(&g), Some(1));
    g.key(KEY_LEFT);
    g.f.run_for(50);
    assert_eq!(selected_window(&g), Some(address_of(&a)));
    g.key(KEY_RIGHT);
    g.f.run_for(50);
    assert_eq!(selected_window(&g), Some(address_of(&b)));
    g.key(KEY_LEFT);
    g.f.run_for(50);
    assert_eq!(active_workspace(&g.f), 1);

    g.f.take_log();
    g.key(KEY_ENTER);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    assert!(
        hyperwm_compositor::desktop::state::focus_state::focus_state().window() == a,
        "alpha has the focus"
    );
    let log = g.f.take_log();
    assert!(
        log.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{log:?}"
    );
    assert_eq!(active_workspace(&g.f), 1);
}

#[test]
fn the_background_policy_follows_the_shell_the_overview_and_the_lock() {
    // docs/OVERVIEW.md sections 13.1 item 1 and 14.4.8: while the overview shows, standalone HyperWM keeps the output's
    // `background` layer surfaces in the work area and an embedded shell its `Wallpaper` elements; nothing while it is
    // closed or the session is locked.
    let g = Glue::new("og2-background");
    let (_a, _sa) = g.window("alpha");
    assert_eq!(render::background_policy(&g.f.monitor), None);
    g.open_settled();
    assert_eq!(
        render::background_policy(&g.f.monitor),
        Some(render::WorkAreaBackground::BackgroundLayers)
    );
    assert_eq!(
        render::background_policy(&Default::default()),
        None,
        "a null monitor"
    );
    g.dispatch("close");
    g.f.run_for(SETTLE_MS);
    assert_eq!(render::background_policy(&g.f.monitor), None);

    let _log = shell();
    g.open_settled();
    assert_eq!(
        render::background_policy(&g.f.monitor),
        Some(render::WorkAreaBackground::ShellWallpaper)
    );
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert_eq!(render::background_policy(&g.f.monitor), None);
    g.f.run_for(SETTLE_MS);
    assert_eq!(render::background_policy(&g.f.monitor), None);
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

#[test]
fn natural_scrolling_reverses_the_wheel_in_the_overview() {
    // docs/OVERVIEW.md section 13.2 item 4: natural scrolling reverses the wheel, as it does elsewhere. With
    // `input:natural_scroll` libinput inverts the wheel's values, so a notch towards the user goes to the desk above.
    let g = Glue::with_options(
        "og2-natural",
        &[
            layout("scrolling"),
            ("input:natural_scroll", ConfigData::Int(1)),
        ],
    );
    let (a, _sa) = g.window_on("alpha", 1);
    let (_b, _sb) = g.window_on("beta", 2);
    config_actions::focus(a.clone()).expect("focus alpha");
    g.open_settled();
    g.move_mouse(g.work_area_centre());
    // Down: desk 2, below desk 1 (section 14.4.1).
    g.key(KEY_DOWN);
    g.f.run_for(50);
    assert_eq!(selected_desk(&g), Some(2));
    // A notch towards the user, reversed: up, back to desk 1.
    g.wheel(true);
    g.f.run_for(50);
    assert_eq!(selected_desk(&g), Some(1));
    assert_eq!(active_workspace(&g.f), 1);
}

#[test]
fn shift_f10_opens_the_menu_and_escape_closes_only_the_menu() {
    // docs/OVERVIEW.md section 13.2 item 7: the Menu key or Shift+F10 opens the selected window's menu; Escape then
    // closes only the menu, and the next Escape goes back to the desk.
    let g = Glue::with_options("og2-menu-keys", &[layout("scrolling")]);
    let (a, sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    g.open_settled();
    g.shift_key(KEY_F10);
    g.f.run_for(50);
    assert_eq!(g.overview(|o| o.menu.level), MenuLevel::Main);
    assert_eq!(g.overview(|o| o.menu.address.clone()), address_of(&a));
    assert!(g.overview(|o| o.menu.keyboard), "opened by a key");
    g.key(KEY_ESC);
    g.f.run_for(50);
    assert!(!g.overview(|o| o.menu.open()));
    assert!(g.overview(|o| o.open), "Escape closed only the menu");
    // F10 without Shift opens nothing.
    g.key(KEY_F10);
    g.f.run_for(50);
    assert!(!g.overview(|o| o.menu.open()));
    g.f.take_log();
    g.key(KEY_ESC);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    let log = g.f.take_log();
    assert!(
        log.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{log:?}"
    );
}

// ---------------------------------------------------------------------------
// Review of the compositor's part of the redesign (unit review-overview2-compositor): the rows' window order from
// every layout end to end (positions, mixed tiled and floating, fullscreen, monocle), the silent move's numbers and
// monitor, and the desktop's focus after a move. Expected values come from docs/OVERVIEW.md section 13, the layouts'
// algorithms (the boxes they give the windows, read back from the desktop model and checked before they are used) and the
// evdev codes, never from running the overview's code under test.
// ---------------------------------------------------------------------------

/// The addresses of the covers of desk `id`'s row, left to right.
fn row_order(g: &Glue, id: i64) -> Vec<String> {
    g.overview(|o| {
        o.rows
            .iter()
            .find(|row| row.desk.desk.id == id)
            .map(|row| row.covers.iter().map(|c| c.address.clone()).collect())
            .unwrap_or_default()
    })
}

/// The centre of a window's layout box (its goal, global logical), the place the model adapter reads.
fn centre(window: &WindowSp) -> Vector2D {
    let b = window.geometric.geometric_box(
        hyperwm_compositor::desktop::view::types::geometric::GeometricValueType::Goal,
    );
    Vector2D::new(b.x + b.w / 2.0, b.y + b.h / 2.0)
}

/// The desktop's focused window.
fn desktop_focus() -> WindowSp {
    hyperwm_compositor::desktop::state::focus_state::focus_state().window()
}

/// The name of a workspace's monitor.
fn monitor_of_workspace(id: i64) -> Option<String> {
    hyperwm_compositor::state::workspace::state::state()
        .workspaces_copy()
        .into_iter()
        .find(|ws| ws.valid() && workspace_id(ws).0 == id)
        .and_then(|ws| ws.monitor.get().lock().try_deref().map(|m| m.name.get()))
}

/// An enabled workspace rule binding `workspace` to `monitor`.
fn bind_workspace(
    workspace: &str,
    monitor: &str,
) -> hyperwm_compositor::config::shared::workspace::workspace_rule_manager::SpWorkspaceRule {
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = workspace.to_string();
    rule.monitor = monitor.to_string();
    rule.set_enabled(true);
    workspace_rule_mgr().pin().add(rule)
}

/// a, b and c mapped in turn under `algo`, then a and c swapped (`swapwindow`: the algorithm swaps them, the space lays
/// them out again): c stands where a stood, the left part of the work area, b at the top of the right part, a at its
/// bottom (dwindle splits to the right and below with `force_split 2`; master keeps its master on the left and stacks
/// the others top to bottom on the right). Without an order of the layout's own, the row orders the windows by their
/// centre's x, then its y (docs/OVERVIEW.md section 13.2 item 3): c, then b above a, which share their centre's x. The
/// client order, a, b, c, would be the opposite.
fn rows_order_windows_by_position(name: &str, algo: &str) {
    let g = Glue::with_options(
        name,
        &[layout(algo), ("dwindle:force_split", ConfigData::Int(2))],
    );
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    let (c, _sc) = g.window("gamma");
    let space = a.workspace.get().space();
    space
        .algorithm()
        .swap_targets(a.layout_target(), c.layout_target());
    space.recalculate(Default::default());
    let (pa, pb, pc) = (centre(&a), centre(&b), centre(&c));
    assert!(
        pc.x < pb.x && (pb.x - pa.x).abs() < 0.5 && pb.y < pa.y,
        "{algo}: the layout's boxes: a {pa:?}, b {pb:?}, c {pc:?}"
    );
    assert_eq!(order_of(1), None, "{algo} keeps no order of its own");
    g.open_settled();
    assert_eq!(row_order(&g, 1), addresses(&[&c, &b, &a]), "{algo}");
}

#[test]
fn dwindle_s_row_orders_its_windows_by_position() {
    rows_order_windows_by_position("og2r-position-dwindle", "dwindle");
}

#[test]
fn master_s_row_orders_its_windows_by_position() {
    rows_order_windows_by_position("og2r-position-master", "master");
}

#[test]
fn a_floating_window_takes_its_place_among_dwindle_s_windows_by_position() {
    // docs/OVERVIEW.md section 13.2 item 3, a desk of tiled and floating windows in a layout without an order of its
    // own: all of them by position. Dwindle lays a and b out side by side (a's centre left of b's); c, floating,
    // 400x300 at (1000, 100), has its centre at (1200, 250), between theirs: a, c, b (the client order is a, b, c).
    let g = Glue::with_options(
        "og2r-dwindle-floating",
        &[
            layout("dwindle"),
            ("dwindle:force_split", ConfigData::Int(2)),
        ],
    );
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    let (c, _sc) = g.window("gamma");
    config_actions::float_window(config_actions::TogglableAction::Enable, Some(c.clone()))
        .expect("c floats");
    config_actions::resize(Vector2D::new(400.0, 300.0), false, Some(c.clone())).expect("resized");
    config_actions::move_(Vector2D::new(1000.0, 100.0), false, Some(c.clone())).expect("moved");
    a.workspace.get().space().recalculate(Default::default());
    assert!(c.is_floating());
    let (pa, pb, pc) = (centre(&a), centre(&b), centre(&c));
    assert_eq!((pc.x, pc.y), (1200.0, 250.0), "c's box");
    assert!(pa.x < pc.x && pc.x < pb.x, "a {pa:?}, b {pb:?}, c {pc:?}");
    g.open_settled();
    assert_eq!(row_order(&g, 1), addresses(&[&a, &c, &b]));
}

#[test]
fn scrolling_s_floating_windows_follow_its_columns_and_a_fullscreen_one_keeps_its_column() {
    // docs/OVERVIEW.md sections 13.2 item 3 and 14.4.3: the layout's order where it has one, the windows it does not
    // order after them. Scrolling's columns are a, b, c; c, floated and put 400x300 at (40, 40) (its centre at (240,
    // 190), left of every column), leaves the tape and follows the columns a, b. b in fullscreen keeps its column
    // (its box is the whole monitor, its centre in the middle). On opening, the focused window, b, is the selected one.
    let g = Glue::with_options("og2r-scrolling-mixed", &[layout("scrolling")]);
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    let (c, _sc) = g.window("gamma");
    assert_eq!(order_of(1), Some(addresses(&[&a, &b, &c])));
    config_actions::float_window(config_actions::TogglableAction::Enable, Some(c.clone()))
        .expect("c floats");
    config_actions::resize(Vector2D::new(400.0, 300.0), false, Some(c.clone())).expect("resized");
    config_actions::move_(Vector2D::new(40.0, 40.0), false, Some(c.clone())).expect("moved");
    config_actions::fullscreen_window(
        hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode::Fullscreen,
        false,
        Some(b.clone()),
    )
    .expect("b in fullscreen");
    config_actions::focus(b.clone()).expect("focus beta");
    a.workspace.get().space().recalculate(Default::default());
    assert!(c.is_floating());
    assert_eq!((centre(&c).x, centre(&c).y), (240.0, 190.0), "c's box");
    assert!(centre(&c).x < centre(&a).x);
    assert_eq!(
        (centre(&b).x, centre(&b).y),
        (960.0, 540.0),
        "b fills the monitor"
    );
    // The tape keeps a and b; the overview's model has that order.
    assert_eq!(order_of(1), Some(addresses(&[&a, &b])));
    g.open_settled();
    assert_eq!(row_order(&g, 1), addresses(&[&a, &b, &c]));
    assert_eq!(selected_window(&g), Some(address_of(&b)));
}

#[test]
fn monocle_s_row_follows_its_cycle_and_opens_on_its_focused_window() {
    // docs/OVERVIEW.md section 13.2 item 3: monocle's cycle order (its list, which `swapwindow` reorders: c, b, a after
    // a and c are swapped), not the positions, which are the same for every monocle window and would keep the client
    // order a, b, c. The desk's focused window, b, is the selected one when the overview opens.
    let g = Glue::with_options("og2r-monocle-row", &[layout("monocle")]);
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    let (c, _sc) = g.window("gamma");
    let space = a.workspace.get().space();
    space
        .algorithm()
        .swap_targets(a.layout_target(), c.layout_target());
    space.recalculate(Default::default());
    config_actions::focus(b.clone()).expect("focus beta");
    assert_eq!(centre(&a), centre(&b));
    assert_eq!(centre(&b), centre(&c));
    g.open_settled();
    assert_eq!(row_order(&g, 1), addresses(&[&c, &b, &a]));
    assert_eq!(selected_window(&g), Some(address_of(&b)));
}

#[test]
fn after_the_desk_s_last_window_moved_away_no_focus_is_left_on_it() {
    // Fix: docs/OVERVIEW.md section 13.1 item 5, after a move the focus does not go to the other desk. While the
    // overview holds the keyboard, the silent move's own refocus is refused, and with no window left on the running
    // desk the hand-back finds none: the desktop's focus stayed on the moved window, out of sight on its new desk, and
    // a key binding (`killactive`) closed it there. When nothing takes the keyboard back, a focus out of sight is
    // dropped, as the refocus drops it when the shell's overview layer let go.
    let g = Glue::with_options("og2r-last-window-moved", &[layout("scrolling")]);
    let (b, sb) = g.window("beta");
    config_actions::focus(b.clone()).expect("focus beta");
    g.open_settled();
    // Shift+Down from the lowest desk: "New desktop", workspace 2 (one above the highest desk, 1).
    g.shift_key(KEY_DOWN);
    g.f.run_for(SETTLE_MS);
    assert_eq!(workspace_of(&b), 2);
    assert_eq!(active_workspace(&g.f), 1);
    assert_eq!(selected_desk(&g), Some(1));
    g.f.take_log();
    g.key(KEY_ESC);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    assert_eq!(active_workspace(&g.f), 1);
    assert!(
        desktop_focus() != b,
        "the focus is not left on the moved window"
    );
    let seat = g.f.take_log();
    assert!(
        !seat.contains(&SeatEvent::KeyboardEnter { surface: sb.id() }),
        "{seat:?}"
    );
    // `killactive` acts on the focused window: none.
    let _ = config_actions::close_window(None);
    assert_eq!(desktop_state_support::backend_of(&b).closes.get(), 0);
}

#[test]
fn new_desktop_is_one_above_the_monitor_s_highest_desk() {
    // docs/OVERVIEW.md sections 13.2 item 2 and 14.4.4: "New desktop" makes a pending desk with the add-desk number
    // of the desk model (`side_desk_id` on the right: one above the monitor's highest desk, skipping taken numbers),
    // and the window moves to a workspace of that number. Desks 1 and 3: the new one is 4, not the lowest free number,
    // 2.
    let g = Glue::with_options("og2r-new-desktop-number", &[layout("scrolling")]);
    let (_a, _sa) = g.window_on("alpha", 1);
    let (b, _sb) = g.window_on("beta", 1);
    let (_c, _sc) = g.window_on("gamma", 3);
    config_actions::focus(b.clone()).expect("focus beta");
    g.open_settled();
    g.key(KEY_COMPOSE);
    g.f.run_for(50);
    g.key(KEY_ENTER);
    g.f.run_for(50);
    let entries = g.overview(|o| o.menu_entries());
    let new = entries
        .iter()
        .position(|e| *e == MenuEntry::NewDesktop)
        .expect("New desktop");
    for _ in 0..new {
        g.key(KEY_DOWN);
    }
    g.key(KEY_ENTER);
    g.f.run_for(SETTLE_MS);
    assert_eq!(workspace_of(&b), 4);
    assert!(!workspace_exists(2));
    assert_eq!(active_workspace(&g.f), 1);
    assert_eq!(selected_desk(&g), Some(1));
    assert!(g.overview(|o| o.open));
}

#[test]
fn new_desktop_takes_the_first_number_of_the_monitor_s_range() {
    // docs/OVERVIEW.md sections 13.2 item 2 and 12.4.1: rules for 11 and 19 on the monitor make its range 11 to 19
    // (the lowest and highest numbers of its rules); desk 1 lies outside it, so the add-desk number is the range's
    // first number, 11, and the workspace is made on the monitor.
    let g = Glue::with_options("og2r-new-desktop-range", &[layout("scrolling")]);
    let first = bind_workspace("11", OUTPUT);
    let last = bind_workspace("19", OUTPUT);
    let (a, _sa) = g.window("alpha");
    config_actions::focus(a.clone()).expect("focus alpha");
    g.open_settled();
    g.shift_key(KEY_DOWN);
    g.f.run_for(SETTLE_MS);
    assert_eq!(workspace_of(&a), 11);
    assert_eq!(monitor_of_workspace(11).as_deref(), Some(OUTPUT));
    assert_eq!(active_workspace(&g.f), 1);
    assert_eq!(selected_desk(&g), Some(1));
    workspace_rule_mgr().pin().remove(&first);
    workspace_rule_mgr().pin().remove(&last);
}

#[test]
fn a_move_to_a_new_number_makes_its_workspace_on_the_window_s_monitor_and_keeps_the_focus() {
    // Fix: docs/OVERVIEW.md sections 13.1 item 5 and 14.4.8. The overview's move to a number no workspace has
    // (`Action::MoveWindow`, as "New desktop" sends it) made that workspace on the focused monitor, as
    // `movetoworkspacesilent` makes it, so "New desktop" in an overview on another monitor relied on focusing that
    // monitor first. It is made on the monitor of the window's desk; the focused monitor and every monitor's
    // workspace stay.
    let g = Glue::with_options("og2r-new-number-monitor", &[layout("scrolling")]);
    let second = second_monitor(&g);
    let (_a, _sa) = g.window_on("alpha", 1);
    let (b, _sb) = g.window("beta");
    config_actions::move_to_workspace_str("5", true, Some(b.clone())).expect("moved to 5");
    assert_eq!(monitor_of_workspace(5).as_deref(), Some("TEST-2"));
    let focused = || {
        hyperwm_compositor::desktop::state::focus_state::focus_state()
            .monitor()
            .name
            .get()
    };
    assert_eq!(focused(), OUTPUT);
    assert!(!workspace_exists(6));
    hyperwm_compositor::overview::actions::run(&hyperwm_overview::effects::Action::MoveWindow {
        address: address_of(&b),
        workspace: 6,
    });
    assert_eq!(workspace_of(&b), 6);
    assert_eq!(monitor_of_workspace(6).as_deref(), Some("TEST-2"));
    assert_eq!(focused(), OUTPUT);
    assert_eq!(active_workspace(&g.f), 1);
    assert_eq!(workspace_id(&second.active_workspace.get()).0, 5);
}

#[test]
fn new_desktop_in_an_overview_on_another_monitor_keeps_the_focused_monitor_and_workspace() {
    // Fix (integration): docs/OVERVIEW.md section 13.1 item 5, the desktop's focused workspace does not change after a
    // move. The overview's move to a made desk focused its own monitor first, as the shell's `focusThisScreen()` did,
    // so "New desktop" in an overview on TEST-2 while TEST-1 had the focus made TEST-2's workspace 5 the focused one.
    // TEST-2 shows workspace 5 with beta, its only desk: Shift+Down moves beta to a new desk, one above the monitor's
    // highest desk (`side_desk_id` on the right): 6, made on TEST-2. TEST-1 keeps the focus with workspace 1.
    let g = Glue::with_options("og2i-new-desktop-other-monitor", &[layout("scrolling")]);
    let second = second_monitor(&g);
    let (_a, _sa) = g.window_on("alpha", 1);
    let (b, _sb) = g.window("beta");
    config_actions::move_to_workspace_str("5", true, Some(b.clone())).expect("moved to 5");
    assert_eq!(monitor_of_workspace(5).as_deref(), Some("TEST-2"));
    let focused_monitor = || {
        hyperwm_compositor::desktop::state::focus_state::focus_state()
            .monitor()
            .name
            .get()
    };
    let focused_workspace = || {
        workspace_id(
            &hyperwm_compositor::desktop::state::focus_state::focus_state()
                .monitor()
                .active_workspace
                .get(),
        )
        .0
    };
    assert_eq!(focused_monitor(), OUTPUT);
    assert_eq!(focused_workspace(), 1);
    assert!(!workspace_exists(6));

    g.dispatch("open TEST-2");
    g.f.run_for(SETTLE_MS);
    assert!(G_OVERVIEW_MANAGER.pin().shows("TEST-2"));
    g.shift_key(KEY_DOWN);
    g.f.run_for(SETTLE_MS);

    assert_eq!(workspace_of(&b), 6, "beta moved to the new desk");
    assert_eq!(monitor_of_workspace(6).as_deref(), Some("TEST-2"));
    assert_eq!(focused_monitor(), OUTPUT, "the focused monitor stays");
    assert_eq!(focused_workspace(), 1, "the focused workspace stays");
    assert_eq!(active_workspace(&g.f), 1);
    assert_eq!(workspace_id(&second.active_workspace.get()).0, 5);
    assert!(G_OVERVIEW_MANAGER.pin().shows("TEST-2"));
}

#[test]
fn after_a_move_escape_hands_the_keyboard_to_the_desk_s_window_not_the_moved_one() {
    // docs/OVERVIEW.md section 13.1 item 5: after a move the focus does not go to the other desk. Desks 1 and 2 stand
    // desk 1 above desk 2 (section 14.4.1), so Shift+Down moves the focused window, beta, from desk 1 to desk 2; Escape
    // then returns to desk 1, whose most recent window, alpha, gets the keyboard (the hand-back); desk 2 is not shown.
    let g = Glue::with_options("og2r-move-hand-back", &[layout("scrolling")]);
    let (a, sa) = g.window_on("alpha", 1);
    let (b, sb) = g.window_on("beta", 1);
    let (_c, _sc) = g.window_on("gamma", 2);
    config_actions::focus(a.clone()).expect("focus alpha");
    config_actions::focus(b.clone()).expect("focus beta");
    g.open_settled();
    assert_eq!(selected_window(&g), Some(address_of(&b)));
    g.shift_key(KEY_DOWN);
    g.f.run_for(SETTLE_MS);
    assert_eq!(workspace_of(&b), 2);
    assert_eq!(selected_desk(&g), Some(1));
    g.f.take_log();
    g.key(KEY_ESC);
    g.f.run_for(SETTLE_MS);
    assert!(!g.shows());
    assert_eq!(active_workspace(&g.f), 1);
    assert!(desktop_focus() == a, "alpha has the focus");
    let seat = g.f.take_log();
    assert!(
        seat.contains(&SeatEvent::KeyboardEnter { surface: sa.id() }),
        "{seat:?}"
    );
    assert!(
        !seat.contains(&SeatEvent::KeyboardEnter { surface: sb.id() }),
        "{seat:?}"
    );
}

#[test]
fn a_reversed_vertical_scrolling_direction_orders_its_strips_as_they_stand_on_screen() {
    // `scrolling:direction up` lays the tape out vertically from the bottom (`calculate_strip_box` flips the primary
    // axis): the strips of a, b and c, mapped in turn, stand c, b, a from top to bottom, and the row orders them as they
    // stand (docs/OVERVIEW.md section 13.2 item 3, the layout's own order as on screen).
    let g = Glue::with_options(
        "og2r-order-scrolling-up",
        &[
            layout("scrolling"),
            ("scrolling:direction", ConfigData::String("up".to_string())),
        ],
    );
    let (a, _sa) = g.window("alpha");
    let (b, _sb) = g.window("beta");
    let (c, _sc) = g.window("gamma");
    let y = |w: &WindowSp| w.layout_target().position().y;
    assert!(y(&c) < y(&b) && y(&b) < y(&a), "the strips' boxes");
    assert_eq!(order_of(1), Some(addresses(&[&c, &b, &a])));
    g.open_settled();
    assert_eq!(row_order(&g, 1), addresses(&[&c, &b, &a]));
}
