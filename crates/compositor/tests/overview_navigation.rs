// HyperWM tests of the built-in navigation gesture (docs/OVERVIEW.md sections 1 item 7, 4 and 12.6): with the overview enabled, a simulated touchscreen swipe from the bottom edge
// (`gestures:bottom_swipe_touch`, the bottom swipe zone) goes through hypertk-gestures' recogniser and the
// router to the built-in binding, which drives hyperwm-overview's navigation: a slow swipe up opens the overview, a
// quick one goes home, one to the right along the edge switches to the previous window; the test shell gets
// `Event::Navigation` for every outcome but nothing; with the overview disabled the bottom swipe takes the path of the
// `bottomswipe` IPC events as before. Expected outcomes come from hyper-shell's navigation at fd0c645 (the slow swipe
// opens the overview, the quick swipe goes home, to the right is the previous window) and docs/OVERVIEW.md section
// 12.4.5, never from running the code under test. The fleet Overview 2 (docs/OVERVIEW.md sections 13.2 item 12,
// 14.4.7 and 14.6) adds the windows' flights: a slow swipe ends in the overview with the running desk's window on its
// cover in the middle, a quick one goes home and no window leaves its place, one along the edge switches windows and
// no window leaves its place; the expected geometry is worked out by hand from section 13.2 item 10 next to each
// number.
//
// The compositor runs in process (crates/compositor/tests/gestures_support: a display, the managers, a 1920 × 1080
// monitor with workspaces 1 and 2, the gesture recognition and a touch device that is a plain object, so no device
// node is opened), with the overview's manager on a theme given directly, no fonts and no desktop entries (nothing is
// read from the user's dconf database, fonts or applications). Nothing touches the user's session, $XDG_RUNTIME_DIR
// or /tmp.
//
// Owner (fleet Overview): unit overview-navigation; docs/OVERVIEW.md section 12.6.
// Owner (fleet Overview 2): unit overview2-navigation; docs/OVERVIEW.md section 14.6.

#[path = "embed_support/mod.rs"]
mod embed_support;
mod gestures_support;

use gestures_support::{Desk, ms, test_touch};
use hypertk_gestures::{TouchEvent, Vec2};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::{FOCUS_REASON_KEYBIND, focus_state};
use hyperwm_compositor::devices::i_touch::ITouch;
use hyperwm_compositor::embed::model::output_id;
use hyperwm_compositor::embed::registration::{start_shell, stop_shell};
use hyperwm_compositor::managers::input::gesture_recognition::G_GESTURE_RECOGNITION;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::overview::apps::AppIdentities;
use hyperwm_compositor::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use hyperwm_compositor::overview::navigation;
use hyperwm_compositor::overview::text::FontMeasurer;
use hyperwm_compositor::overview::theme::{ShellSettings, ThemeSource};
use hyperwm_embed::Event;
use hyperwm_embed::overview::NavigationOutcome;
use hyperwm_overview::effects::Action;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::Sp;

/// The fixture's monitor.
const MONITOR: &str = "A-1";

struct Fixture {
    d: Desk,
    log: embed_support::SharedLog,
    dev: Sp<dyn ITouch>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        navigation::reset();
        G_OVERVIEW_MANAGER.reset();
        stop_shell();
    }
}

/// The desk with the bottom swipe on, `desktop:overview` as given, a test shell that passes every gesture on, and the
/// overview's manager.
fn fixture(overview: bool) -> Fixture {
    let d = Desk::with_options(&[
        ("gestures:bottom_swipe_touch", ConfigData::Bool(true)),
        ("desktop:overview", ConfigData::Bool(overview)),
    ]);
    let log = embed_support::new_log();
    start_shell(
        embed_support::factory(&log, embed_support::Hooks::default()),
        embed_support::default_policy(),
    );
    G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
        ThemeSource::with_settings(ShellSettings::default(), false),
        FontMeasurer::with_dirs(&[]),
        AppIdentities::with_dirs(&[], &[]),
    ));
    let dev = test_touch("");
    Fixture { d, log, dev }
}

fn touch(device: &Sp<dyn ITouch>, events: &[TouchEvent]) {
    for e in events {
        let recognition = G_GESTURE_RECOGNITION.pin();
        recognition.touch_event(device.clone(), *e);
        if !matches!(e, TouchEvent::Frame { .. }) {
            recognition.touch_event(device.clone(), TouchEvent::Frame { time: e.time() });
        }
    }
}

fn down(t: u64, x: f64, y: f64) -> TouchEvent {
    TouchEvent::Down {
        time: ms(t),
        slot: 0,
        position: Vec2::new(x, y),
    }
}

fn motion(t: u64, x: f64, y: f64) -> TouchEvent {
    TouchEvent::Motion {
        time: ms(t),
        slot: 0,
        position: Vec2::new(x, y),
    }
}

fn up(t: u64) -> TouchEvent {
    TouchEvent::Up {
        time: ms(t),
        slot: 0,
    }
}

/// The outcomes of the `Event::Navigation`s the test shell got.
fn navigation_events(log: &embed_support::SharedLog) -> Vec<NavigationOutcome> {
    log.borrow()
        .events_of(0)
        .into_iter()
        .filter_map(|e| match e {
            Event::Navigation { outcome, .. } => Some(outcome),
            _ => None,
        })
        .collect()
}

fn recents_screen() -> Option<String> {
    G_OVERVIEW_MANAGER
        .pin()
        .overviews
        .borrow()
        .shared
        .recents_screen
        .clone()
}

fn client_touch_consumed(device: &Sp<dyn ITouch>) -> bool {
    G_INPUT_MANAGER
        .pin()
        .touch_data
        .borrow()
        .consumed_touches
        .iter()
        .any(|t| t.device == *device && t.id == 0)
}

/// A slow swipe up from the bottom edge: 8 px every 16 ms (0.5 dp per ms at 1 px per dp, slower than a home fling and
/// past the 36 dp pause slop) to 160 px, lifted 16 ms after the last motion.
fn slow_swipe_up(dev: &Sp<dyn ITouch>) {
    touch(dev, &[down(1000, 960.0, 1075.0)]);
    for i in 1..=20_u64 {
        touch(
            dev,
            &[motion(1000 + 16 * i, 960.0, 1075.0 - 8.0 * i as f64)],
        );
    }
    touch(dev, &[up(1000 + 16 * 21)]);
}

/// A quick swipe up: 40 px every 16 ms (2.5 dp per ms, faster than the home fling of 1 dp per ms) to 120 px.
fn quick_swipe_up(dev: &Sp<dyn ITouch>) {
    touch(
        dev,
        &[
            down(1000, 960.0, 1075.0),
            motion(1016, 960.0, 1035.0),
            motion(1032, 960.0, 995.0),
            motion(1048, 960.0, 955.0),
            up(1056),
        ],
    );
}

/// A swipe to the right along the bottom edge, 100 px.
fn swipe_right_along_the_edge(dev: &Sp<dyn ITouch>) {
    touch(
        dev,
        &[
            down(1000, 960.0, 1070.0),
            motion(1016, 1000.0, 1069.0),
            motion(1032, 1040.0, 1069.0),
            motion(1200, 1060.0, 1068.0),
            up(1400),
        ],
    );
}

fn window(f: &Fixture, app: &str, x: f64) -> WindowSp {
    let w = f.d.window(app, CBox::new(x, 0.0, 800.0, 600.0));
    focus_state().full_window_focus(w.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);
    w
}

#[test]
fn the_overview_takes_the_bottom_swipe_only_while_enabled() {
    let f = fixture(true);
    assert!(navigation::takes_bottom_swipe());
    drop(f);
    let f = fixture(false);
    assert!(!navigation::takes_bottom_swipe());
    drop(f);
    // Without the overview's manager the bottom swipe keeps its IPC events.
    let _d = Desk::with_options(&[("gestures:bottom_swipe_touch", ConfigData::Bool(true))]);
    assert!(!navigation::takes_bottom_swipe());
}

#[test]
fn a_slow_touchscreen_swipe_up_opens_the_overview() {
    let f = fixture(true);
    let _w = window(&f, "app.a", 0.0);
    touch(
        &f.dev,
        &[down(1000, 960.0, 1075.0), motion(1016, 960.0, 1067.0)],
    );
    for i in 2..=20_u64 {
        touch(
            &f.dev,
            &[motion(1000 + 16 * i, 960.0, 1075.0 - 8.0 * i as f64)],
        );
    }
    assert!(navigation::swipe_under_way());
    assert!(
        client_touch_consumed(&f.dev),
        "the client sees no more of the finger"
    );
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let overviews = mgr.overviews.borrow();
        let swipe = overviews
            .navigation
            .swipe
            .as_ref()
            .expect("the overview took the swipe");
        assert_eq!(swipe.output, MONITOR);
        assert!(swipe.active);
        assert!(swipe.live_tile, "a slow swipe brings the live tile in");
        assert_eq!(swipe.origin.y, 1075.0);
    }
    touch(&f.dev, &[up(1000 + 16 * 21)]);
    assert!(!navigation::swipe_under_way());
    assert_eq!(recents_screen().as_deref(), Some(MONITOR));
    assert_eq!(navigation_events(&f.log), [NavigationOutcome::Overview]);
}

#[test]
fn a_quick_touchscreen_swipe_up_goes_home() {
    let f = fixture(true);
    let _w = window(&f, "app.a", 0.0);
    quick_swipe_up(&f.dev);
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let overviews = mgr.overviews.borrow();
        let swipe = overviews
            .navigation
            .swipe
            .as_ref()
            .expect("the overview took the swipe");
        assert!(!swipe.active);
        assert_eq!(swipe.target, hypertk_gestures::NavigationOutcome::Home);
        assert!(
            swipe.held_back,
            "a quick swipe never brings the overview in"
        );
    }
    assert_eq!(recents_screen(), None);
    // The shell raises its home screen on the event.
    assert_eq!(navigation_events(&f.log), [NavigationOutcome::Home]);
}

#[test]
fn a_touchscreen_swipe_to_the_right_along_the_edge_switches_to_the_previous_window() {
    let f = fixture(true);
    let a = window(&f, "app.a", 0.0);
    let b = window(&f, "app.b", 900.0);
    assert!(focus_state().window() == b);
    swipe_right_along_the_edge(&f.dev);
    assert!(
        focus_state().window() == a,
        "the previous window has the focus"
    );
    assert_eq!(navigation_events(&f.log), [NavigationOutcome::Previous]);
    assert_eq!(recents_screen(), None);
}

#[test]
fn a_swipe_that_springs_back_is_not_reported() {
    let f = fixture(true);
    // Along the edge, short of the 48 dp switch distance, slowly.
    touch(
        &f.dev,
        &[
            down(1000, 960.0, 1070.0),
            motion(1016, 980.0, 1070.0),
            motion(1200, 990.0, 1070.0),
            up(1400),
        ],
    );
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let overviews = mgr.overviews.borrow();
        let swipe = overviews
            .navigation
            .swipe
            .as_ref()
            .expect("the overview took the swipe");
        assert_eq!(swipe.target, hypertk_gestures::NavigationOutcome::None);
    }
    assert!(navigation_events(&f.log).is_empty());
}

#[test]
fn from_the_open_overview_a_swipe_up_closes_it() {
    let f = fixture(true);
    let _w = window(&f, "app.a", 0.0);
    slow_swipe_up(&f.dev);
    assert_eq!(recents_screen().as_deref(), Some(MONITOR));
    // Past 1 − 0.5^(1/6) of the screen's height (about 118 px of 1080) at an ordinary pace.
    touch(&f.dev, &[down(2000, 960.0, 1075.0)]);
    for i in 1..=20_u64 {
        touch(
            &f.dev,
            &[motion(2000 + 16 * i, 960.0, 1075.0 - 8.0 * i as f64)],
        );
    }
    touch(&f.dev, &[up(2000 + 16 * 21)]);
    assert_eq!(recents_screen(), None);
    assert_eq!(
        navigation_events(&f.log),
        [NavigationOutcome::Overview, NavigationOutcome::Overview]
    );
}

#[test]
fn a_switch_with_a_shell_overlay_open_waits_260_ms() {
    let f = fixture(true);
    let a = window(&f, "app.a", 0.0);
    let b = window(&f, "app.b", 900.0);
    // The shell shows its app drawer on the monitor.
    let host = f.log.borrow().host();
    host.set_shell_overlay(output_id(&f.d.monitor), true)
        .expect("the overlay flag");
    G_OVERVIEW_MANAGER.pin().refresh_model();
    swipe_right_along_the_edge(&f.dev);
    assert!(focus_state().window() == b, "not yet");
    assert_eq!(navigation_events(&f.log), [NavigationOutcome::Previous]);
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let overviews = mgr.overviews.borrow();
        assert_eq!(
            overviews.navigation.pending_dispatch,
            Some(Action::FocusLast)
        );
        assert!(overviews.navigation_deadline().is_some());
    }
    // The clock at the deadline.
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let deadline = mgr
            .overviews
            .borrow()
            .navigation_deadline()
            .expect("the deadline");
        mgr.overviews.borrow_mut().advance(deadline);
        mgr.flush();
    }
    assert!(
        focus_state().window() == a,
        "the previous window after the delay"
    );
}

#[test]
fn with_the_overview_disabled_the_bottom_swipe_keeps_its_ipc_path() {
    let f = fixture(false);
    let _w = window(&f, "app.a", 0.0);
    slow_swipe_up(&f.dev);
    assert!(!navigation::swipe_under_way());
    assert!(
        G_OVERVIEW_MANAGER
            .pin()
            .overviews
            .borrow()
            .navigation
            .swipe
            .is_none(),
        "the overview's navigation never saw it"
    );
    // patch 0004's begin took the finger from the client (and posted `bottomswipe>>begin`).
    assert!(client_touch_consumed(&f.dev));
    assert_eq!(recents_screen(), None);
    assert!(navigation_events(&f.log).is_empty());
}

// Added by review-overview-compositor for the glue's fixes of the navigation swipe; overview-navigation keeps or
// completes it.

/// The finger down at the bottom edge and moved slowly up 20 × 8 px (the live tile comes in), not lifted.
fn slow_swipe_up_held(dev: &Sp<dyn ITouch>) {
    touch(dev, &[down(1000, 960.0, 1075.0)]);
    for i in 1..=20_u64 {
        touch(
            dev,
            &[motion(1000 + 16 * i, 960.0, 1075.0 - 8.0 * i as f64)],
        );
    }
}

fn navigation_active() -> bool {
    G_OVERVIEW_MANAGER
        .pin()
        .overviews
        .borrow()
        .navigation
        .active()
}

fn phase() -> hyperwm_overview::overview::Phase {
    G_OVERVIEW_MANAGER
        .pin()
        .overviews
        .borrow()
        .outputs
        .get(MONITOR)
        .expect("the monitor's overview")
        .phase
}

#[test]
fn a_lock_during_a_swipe_ends_it_cancelled() {
    // Fix: the session locking under a swipe cancels the overview's navigation (the live tile returns to the desk,
    // the card leaves) before the lock refuses its events; it stayed under way, with its card, after the unlock.
    use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
    let f = fixture(true);
    let _w = window(&f, "app.a", 0.0);
    slow_swipe_up_held(&f.dev);
    assert!(navigation_active());
    assert_eq!(phase(), hyperwm_overview::overview::Phase::Gesture);
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(!navigation_active(), "the lock ended the swipe");
    assert_ne!(phase(), hyperwm_overview::overview::Phase::Gesture);
    // The finger lifts while locked, the session unlocks: nothing opens, the shell was told nothing.
    touch(&f.dev, &[up(1000 + 16 * 21)]);
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    assert!(!navigation_active());
    assert!(!navigation::swipe_under_way());
    assert_eq!(recents_screen(), None);
    assert!(navigation_events(&f.log).is_empty());
}

#[test]
fn a_touchscreen_removed_during_a_swipe_ends_it_cancelled() {
    // Fix: the device going away under a swipe the overview took cancels its navigation, as the edges' workspace
    // swipe is cancelled; it stayed under way.
    let f = fixture(true);
    let _w = window(&f, "app.a", 0.0);
    slow_swipe_up_held(&f.dev);
    assert!(navigation_active());
    G_GESTURE_RECOGNITION
        .pin()
        .update_touch_device(f.dev.clone(), None);
    assert!(!navigation_active());
    assert!(!navigation::swipe_under_way());
    assert_ne!(phase(), hyperwm_overview::overview::Phase::Gesture);
    assert_eq!(recents_screen(), None);
    assert!(navigation_events(&f.log).is_empty());
}

#[test]
fn a_new_manager_forgets_the_swipe_of_the_one_before() {
    // Fix: the manager going away forgets the swipe under way, so that a later manager's bottom swipes do not take
    // the old one's place (with the overview off they would lose their IPC events).
    let f = fixture(true);
    slow_swipe_up_held(&f.dev);
    assert!(navigation::swipe_under_way());
    G_OVERVIEW_MANAGER.reset();
    G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
        ThemeSource::with_settings(ShellSettings::default(), false),
        FontMeasurer::with_dirs(&[]),
        AppIdentities::with_dirs(&[], &[]),
    ));
    assert!(!navigation::swipe_under_way());
    drop(f);
}

// Added by overview2-navigation (fleet Overview 2): the windows' flights that the swipe drives (docs/OVERVIEW.md
// sections 13.2 items 10 and 12, 14.4.7).
//
// The geometry, worked out by hand: the monitor is 1920 × 1080 with no reserved area, so the work area (the view) is
// (0, 0, 1920, 1080) with its centre at (960, 540). The window is 800 × 600 at (0, 0). Its cover fits into 50 % × 55 %
// of the view, 960 × 594, keeping its aspect: scale min(960 / 800, 594 / 600) = min(1.2, 0.99) = 0.99, so 792 × 594.
// At rest, selected, it faces the viewer in the middle: (960 − 396, 540 − 297, 792, 594) = (564, 243, 792, 594), its
// bottom at 837. The drag length, from the screen's bottom edge to that bottom: 1080 − 837 + 0 (no room below the
// work area) = 243.

/// The view rectangle the cover of `address` covers now (exact for a cover facing the viewer), and whether it is
/// drawn.
fn cover_of(address: &str) -> (CBox, bool) {
    let mgr = G_OVERVIEW_MANAGER.pin();
    let overviews = mgr.overviews.borrow();
    let overview = overviews
        .outputs
        .get(MONITOR)
        .expect("the monitor's overview");
    let cover = overview
        .rows
        .iter()
        .flat_map(|row| row.covers.iter())
        .find(|cover| cover.address == address)
        .unwrap_or_else(|| panic!("a cover of {address}"));
    let rect = cover
        .transform
        .map_rect(hyperwm_overview::geometry::Rect::new(
            0.0,
            0.0,
            cover.face.width,
            cover.face.height,
        ));
    (
        CBox::new(rect.x, rect.y, rect.width, rect.height),
        cover.visible,
    )
}

fn near(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-6
}

/// Steps the overview's clock every 16 ms for `duration_ms` from a moment past every swipe event, then applies its
/// effects (the frames the compositor would draw).
fn run_frames(duration_ms: u64) {
    let mgr = G_OVERVIEW_MANAGER.pin();
    let start = OverviewManager::now() + std::time::Duration::from_millis(1000);
    let mut t = 0;
    while t <= duration_ms {
        mgr.overviews
            .borrow_mut()
            .advance(start + std::time::Duration::from_millis(t));
        mgr.flush();
        t += 16;
    }
}

fn shown() -> bool {
    G_OVERVIEW_MANAGER.pin().shows(MONITOR)
}

#[test]
fn a_slow_touchscreen_swipe_ends_in_the_overview_with_the_window_on_its_cover() {
    let f = fixture(true);
    let w = window(&f, "app.a", 0.0);
    let address = hyperwm_compositor::overview::model::address_of(&w);
    slow_swipe_up_held(&f.dev);
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let overviews = mgr.overviews.borrow();
        let overview = overviews
            .outputs
            .get(MONITOR)
            .expect("the monitor's overview");
        let area = overview.profile.work_area;
        assert_eq!(
            (area.x, area.y, area.width, area.height),
            (0.0, 0.0, 1920.0, 1080.0),
            "no reserved area"
        );
        assert_eq!(overview.phase, hyperwm_overview::overview::Phase::Gesture);
        // The window flies with the finger's rise of 20 × 8 = 160 px: progress 160 / 243.
        assert!(
            near(overview.progress, 160.0 / 243.0),
            "progress {}",
            overview.progress
        );
        assert!(
            near(overview.drag_length(), 243.0),
            "{}",
            overview.drag_length()
        );
        assert!(
            near(overviews.navigation.card.overview_distance, 243.0),
            "the card's overview distance is the cover's bottom: {}",
            overviews.navigation.card.overview_distance
        );
        assert_eq!(
            overview.selected_window().as_deref(),
            Some(address.as_str())
        );
    }
    // On its way: between its place (0, 0, 800, 600) and its cover (564, 243, 792, 594).
    let (rect, _) = cover_of(&address);
    assert!(rect.x > 0.0 && rect.x < 564.0, "{rect:?}");
    assert!(rect.y > 0.0 && rect.y < 243.0, "{rect:?}");
    touch(&f.dev, &[up(1000 + 16 * 21)]);
    assert_eq!(recents_screen().as_deref(), Some(MONITOR));
    assert_eq!(navigation_events(&f.log), [NavigationOutcome::Overview]);
    run_frames(2000);
    assert_eq!(phase(), hyperwm_overview::overview::Phase::Open);
    let (rect, visible) = cover_of(&address);
    assert!(visible);
    for (actual, expected) in [
        (rect.x, 564.0),
        (rect.y, 243.0),
        (rect.w, 792.0),
        (rect.h, 594.0),
    ] {
        assert!(near(actual, expected), "the cover at rest: {rect:?}");
    }
    assert!(shown());
}

#[test]
fn a_quick_touchscreen_swipe_goes_home_and_the_window_stays_in_its_place() {
    let f = fixture(true);
    let _w = window(&f, "app.a", 0.0);
    quick_swipe_up(&f.dev);
    assert_eq!(navigation_events(&f.log), [NavigationOutcome::Home]);
    assert_eq!(phase(), hyperwm_overview::overview::Phase::Closed);
    assert!(!shown(), "the overview never showed");
    run_frames(500);
    assert!(!shown());
    assert_eq!(recents_screen(), None);
}

#[test]
fn a_touchscreen_swipe_along_the_edge_switches_and_no_window_flies() {
    let f = fixture(true);
    let a = window(&f, "app.a", 0.0);
    let b = window(&f, "app.b", 900.0);
    assert!(focus_state().window() == b);
    // To the right: the previous window.
    swipe_right_along_the_edge(&f.dev);
    assert!(focus_state().window() == a);
    assert_eq!(phase(), hyperwm_overview::overview::Phase::Closed);
    assert!(!shown());
    // To the left: the next window.
    touch(
        &f.dev,
        &[
            down(2000, 960.0, 1070.0),
            motion(2016, 920.0, 1069.0),
            motion(2032, 880.0, 1069.0),
            motion(2200, 860.0, 1068.0),
            up(2400),
        ],
    );
    assert!(focus_state().window() == b, "the next window has the focus");
    assert!(!shown());
    assert_eq!(
        navigation_events(&f.log),
        [NavigationOutcome::Previous, NavigationOutcome::Next]
    );
    assert_eq!(recents_screen(), None);
}
