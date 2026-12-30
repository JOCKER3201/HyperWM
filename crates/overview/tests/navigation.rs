// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/navigation/navigation.rs (its tests about the window side of navigation:
//   `names_icons_and_labels_are_the_qml_texts`, `a_slow_swipe_up_with_a_rest_opens_the_overview`,
//   `a_fast_swipe_up_goes_home_and_without_the_live_tile_brings_the_desktop`,
//   `the_overview_starts_only_past_the_slop_at_an_ordinary_pace`,
//   `a_quick_swipe_with_all_apps_open_at_home_closes_it_and_stays_home`,
//   `along_the_edge_switches_windows_through_the_dispatch`,
//   `a_switch_with_an_overlay_open_closes_it_and_dispatches_after_260_ms`,
//   `the_stall_timer_pauses_a_resting_finger_after_300_ms`, `a_swipe_that_does_something_hides_the_keyboard_on_its_screen`,
//   `locked_ignores_everything_and_garbage_does_not_parse`, `from_an_open_overview_a_swipe_up_closes_it`,
//   `the_overview_distance_follows_the_overview_while_it_is_live`)
//   crates/hyper-shell/src/recents/overview_gesture.rs (`a_swipe_begins_updates_and_is_released_as_the_qml_singleton_does`)
//   crates/hyper-shell-logic/src/navigation/gesture.rs (`overview_actions`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the shell's fixture was a headless shell with a 720 × 1280 touch screen whose profile (the assumed 24" diagonal)
// gives 1 px per dp; here `Overviews` gets a model with that output. The `bottomswipe` text events are calls
// (`navigation_begin`, `navigation_move`, `navigation_end`, `navigation_cancel`, `navigation_stall` for the stall timer,
// which the compositor's recogniser keeps); `OverviewGesture.screen` is the overview's phase (`gesture` while the live
// tile follows); the dispatches are `Action`s; the shell's own reactions (raising home, closing its overlays,
// hiding the keyboard) are `Notice::Navigation`, and its overlays are the model's `shell_overlay_open`. The expected
// outcomes come from hypertk-gestures' `NavigationTracker` with the same samples, as the shell's `expected` took them
// from its gesture logic. The rest of this file is HyperWM's own tests (from docs/OVERVIEW.md section 12.4.5), and the
// tests of the windows' flights that the swipe drives (docs/OVERVIEW.md sections 13.2 items 10 and 12, 14.4.7 and
// 14.6), whose expected geometry is worked out by hand from section 13.2 item 10 next to each number.
//
// Owner (fleet Overview): unit overview-navigation; docs/OVERVIEW.md section 12.6.
// Owner (fleet Overview 2): unit overview2-navigation; docs/OVERVIEW.md section 14.6.

mod support;

use hypertk_gestures::navigation::{
    MIN_UP_DISTANCE, PAUSE_TIMEOUT, fallback_distance, overview_close_fraction,
};
use hypertk_gestures::{NavigationContext, NavigationOutcome as Outcome, NavigationTracker, Vec2};
use hyperwm_overview::covers::CoverPose;
use hyperwm_overview::effects::{Action, Effect, NavigationOutcome as Told, Notice};
use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::navigation::card::{icon_of, label_of};
use hyperwm_overview::navigation::{
    DISPATCH_DELAY_MS, EXIT_MS, OverviewAction, Swipe, notice_outcome, overview_action,
};
use hyperwm_overview::overview::{CoverState, GestureInput, Phase};
use hyperwm_overview::profile::Profile;
use support::{Fixture, SCREEN, client, ms, workspace};

/// The swipe's screen: 720 × 1280.
const HEIGHT: f64 = 1280.0;
/// A second output, for an overlay open elsewhere.
const OTHER: &str = "OTHER";

/// The touch screen's profile: 720 × 1280 at scale 1, `px` px per dp, a work area under a 24 dp top band and over a
/// 48 dp bottom band.
fn touch_profile(px: f64) -> Profile {
    Profile {
        screen: Size::new(720.0, HEIGHT),
        scale: 1.0,
        px_per_dp: px,
        work_area: Rect::new(0.0, 24.0 * px, 720.0, HEIGHT - 72.0 * px),
        frame_radius: 0.0,
        touch_first: true,
    }
}

/// The fixture with SCREEN as that touch screen, workspace 1 shown with one window.
fn fixture_px(px: f64) -> Fixture {
    let mut f = Fixture::new();
    let profile = touch_profile(px);
    f.set_model(|model| {
        model.monitors[0].profile = profile;
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN)];
        let mut window = client("a1", 1, 0.0, 0.0, 0);
        window.at = Point::new(profile.work_area.x, profile.work_area.y);
        window.size = profile.work_area.size();
        window.buffer = Some(window.size);
        model.windows = vec![window];
    });
    f.effects();
    f
}

/// The shell's fixture: 1 px per dp.
fn fixture() -> Fixture {
    fixture_px(1.0)
}

/// `begin,HEADLESS-1,TIME,X,Y` at the fixture's time.
fn begin(f: &mut Fixture, x: f64, y: f64) -> std::time::Duration {
    let base = f.time;
    f.overviews.navigation_begin(SCREEN, Point::new(x, y), base);
    base
}

/// `move,T,DX,DY`, T ms after `base`.
fn swipe_move(f: &mut Fixture, base: std::time::Duration, t: f64, dx: f64, dy: f64) {
    let now = base + ms_f(t);
    f.time = f.time.max(now);
    f.overviews.navigation_move(Point::new(dx, dy), now);
}

/// `end,T,DX,DY`, T ms after `base`.
fn swipe_end(f: &mut Fixture, base: std::time::Duration, t: f64, dx: f64, dy: f64) {
    let now = base + ms_f(t);
    f.time = f.time.max(now);
    f.overviews.navigation_end(Point::new(dx, dy), now);
}

fn cancel(f: &mut Fixture) {
    let now = f.time;
    f.overviews.navigation_cancel(now);
}

fn ms_f(t: f64) -> std::time::Duration {
    std::time::Duration::from_secs_f64(t / 1000.0)
}

fn swipe(f: &Fixture) -> &Swipe {
    f.overviews.navigation.swipe.as_ref().expect("a swipe")
}

fn active(f: &Fixture) -> bool {
    f.overviews.navigation.active()
}

fn target(f: &Fixture) -> Outcome {
    f.overviews
        .navigation
        .swipe
        .as_ref()
        .map_or(Outcome::None, |swipe| swipe.target)
}

/// `OverviewGesture.screen == SCREEN`: the overview follows the swipe (its phase is the gesture).
fn followed(f: &Fixture) -> bool {
    f.overview().phase == Phase::Gesture
}

fn recents(f: &Fixture) -> Option<String> {
    f.overviews.shared.recents_screen.clone()
}

/// The swipe the gesture logic would decide for the same samples (dp), from hypertk-gestures' tracker itself.
fn expected(
    px: f64,
    height: f64,
    origin_y: f64,
    moves: &[(f64, f64, f64)],
    end: (f64, f64, f64),
    overview_open: bool,
) -> Outcome {
    let mut tracker = NavigationTracker::new();
    for &(t, dx, dy) in moves.iter().chain(std::iter::once(&end)) {
        tracker.move_to(
            ms_f(t),
            Vec2::new(dx / px, dy / px),
            (height - (origin_y + dy)) / px,
        );
    }
    tracker.state().released(&NavigationContext {
        overview_distance_dp: fallback_distance(height / px),
        overview_open,
        screen_height_dp: height / px,
    })
}

fn navigation_notices(f: &mut Fixture) -> Vec<(String, Told)> {
    f.notices()
        .into_iter()
        .filter_map(|notice| match notice {
            Notice::Navigation { output, outcome } => Some((output, outcome)),
            _ => None,
        })
        .collect()
}

#[test]
fn overview_actions() {
    assert_eq!(
        overview_action(Outcome::Recents, false),
        OverviewAction::OpenOverview
    );
    assert_eq!(overview_action(Outcome::Home, false), OverviewAction::Home);
    assert_eq!(
        overview_action(Outcome::Previous, false),
        OverviewAction::Switch
    );
    assert_eq!(overview_action(Outcome::Next, true), OverviewAction::Switch);
    assert_eq!(overview_action(Outcome::None, false), OverviewAction::None);
    // From an open overview, a swipe up goes back to the desk.
    assert_eq!(
        overview_action(Outcome::Recents, true),
        OverviewAction::CloseOverview
    );
    assert_eq!(
        overview_action(Outcome::Home, true),
        OverviewAction::CloseOverview
    );
    assert_eq!(overview_action(Outcome::None, true), OverviewAction::None);
}

#[test]
fn names_icons_and_labels_are_the_qml_texts() {
    // PORT: the outcome names ("previous", ..., the answers of the text events) stay with the shell.
    let all = [
        Outcome::Previous,
        Outcome::Next,
        Outcome::Home,
        Outcome::Recents,
        Outcome::None,
    ];
    assert_eq!(
        all.map(icon_of),
        [
            "arrow_back",
            "arrow_forward",
            "expand_less",
            "grid_view",
            "expand_less"
        ]
    );
    assert_eq!(
        all.map(label_of),
        ["Previous window", "Next window", "", "Recent apps", ""]
    );
}

#[test]
fn a_slow_swipe_up_with_a_rest_opens_the_overview() {
    let mut f = fixture();
    let px = 1.0;
    let base = begin(&mut f, 360.0, 1275.0);
    assert!(active(&f));
    assert!(swipe(&f).wants_live_tile, "no overlay was open");
    assert!(
        !swipe(&f).live_tile,
        "the overview waits for the swipe to be no quick one"
    );
    assert!(!followed(&f));
    assert_eq!(swipe(&f).px_per_dp, px);
    assert_eq!(swipe(&f).screen_height, HEIGHT);
    let moves = [
        (16.0, 0.0, -40.0 * px),
        (32.0, 0.0, -80.0 * px),
        (48.0, 0.0, -120.0 * px),
        (300.0, 0.0, -121.0 * px),
        (600.0, 0.0, -121.0 * px),
    ];
    for (index, &(t, dx, dy)) in moves.iter().enumerate() {
        swipe_move(&mut f, base, t, dx, dy);
        if index == 2 {
            // 2.5 dp per ms: held back, no card either.
            assert!(!swipe(&f).live_tile);
            assert!(swipe(&f).held_back);
            assert!(!followed(&f));
        }
        if index == 3 {
            // Slowed down past the pause slop: the overview comes in and stays.
            assert!(swipe(&f).live_tile);
            assert!(!swipe(&f).held_back);
            assert!(followed(&f));
        }
    }
    let end = (700.0, 0.0, -121.0 * px);
    let outcome = expected(px, HEIGHT, 1275.0, &moves, end, false);
    assert_eq!(outcome, Outcome::Recents);
    f.effects();
    swipe_end(&mut f, base, end.0, end.1, end.2);
    assert_eq!(target(&f), Outcome::Recents);
    assert!(!active(&f));
    assert_eq!(recents(&f).as_deref(), Some(SCREEN));
    assert!(!followed(&f), "released");
    assert!(!swipe(&f).live_tile);
    assert!(swipe(&f).tile_shown, "the desk followed the finger");
    assert!(
        f.overviews.navigation.card.exit_animation.running(),
        "the card leaves"
    );
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Overview)]
    );
}

#[test]
fn a_fast_swipe_up_goes_home_and_without_the_live_tile_brings_the_desktop() {
    let mut f = fixture();
    let px = 1.0;
    // The shade open on the screen: no live tile, the swipe only decides.
    f.set_model(|model| model.monitors[0].shell_overlay_open = true);
    let base = begin(&mut f, 360.0, 1275.0);
    assert!(!swipe(&f).live_tile);
    let moves = [(16.0, 0.0, -30.0 * px), (32.0, 0.0, -90.0 * px)];
    for &(t, dx, dy) in &moves {
        swipe_move(&mut f, base, t, dx, dy);
    }
    let end = (48.0, 0.0, -160.0 * px);
    assert_eq!(
        expected(px, HEIGHT, 1275.0, &moves, end, false),
        Outcome::Home
    );
    f.effects();
    swipe_end(&mut f, base, end.0, end.1, end.2);
    assert_eq!(target(&f), Outcome::Home);
    // PORT: the desktop comes at once and the shade closes: the shell's `toggle_home` and `close_all` on the notice.
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Home)]
    );
    assert!(f.actions().is_empty());
    f.set_model(|model| model.monitors[0].shell_overlay_open = false);

    // A second quick swipe, with nothing open: the overview never shows, and the windows come back.
    let base = begin(&mut f, 360.0, 1275.0);
    assert!(swipe(&f).wants_live_tile);
    for &(t, dx, dy) in &moves {
        swipe_move(&mut f, base, t, dx, dy);
        assert!(!swipe(&f).live_tile);
        assert!(swipe(&f).held_back, "no card");
    }
    swipe_end(&mut f, base, end.0, end.1, end.2);
    assert_eq!(target(&f), Outcome::Home);
    assert_eq!(
        f.overview().phase,
        Phase::Closed,
        "the overview never began"
    );
    // PORT: on the desktop the quick swipe brings the windows back: the shell's `toggle_home` on the notice.
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Home)]
    );
    assert!(
        swipe(&f).held_back,
        "a quick swipe that went home leaves without a card"
    );
    assert!(!swipe(&f).wants_live_tile);
}

#[test]
fn the_overview_starts_only_past_the_slop_at_an_ordinary_pace() {
    let mut f = fixture();
    let px = 1.0;
    let base = begin(&mut f, 360.0, 1275.0);
    // 0.5 dp per ms, still short of the pause slop (36 dp): held back.
    for i in 1..=4 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, 0.0, -8.0 * i * px);
        assert!(!swipe(&f).live_tile, "{i}");
        assert!(swipe(&f).held_back);
        assert_eq!(target(&f), Outcome::None, "shorter than the pause slop");
    }
    assert!(!followed(&f));
    // Past it at the same pace: the overview comes in and follows.
    for i in 5..=10 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, 0.0, -8.0 * i * px);
    }
    assert!(swipe(&f).live_tile);
    assert!(!swipe(&f).held_back);
    assert!(swipe(&f).tile_shown);
    assert!(followed(&f));
    assert_eq!(target(&f), Outcome::Recents);
    cancel(&mut f);
    assert!(!swipe(&f).held_back);
}

#[test]
fn a_quick_swipe_with_all_apps_open_at_home_closes_it_and_stays_home() {
    let mut f = fixture();
    let px = 1.0;
    // All apps open over the desktop (the shell's overlay on this output).
    f.set_model(|model| model.monitors[0].shell_overlay_open = true);
    let base = begin(&mut f, 360.0, 1275.0);
    assert!(!swipe(&f).wants_live_tile, "all apps is open");
    swipe_move(&mut f, base, 16.0, 0.0, -30.0 * px);
    swipe_move(&mut f, base, 32.0, 0.0, -90.0 * px);
    f.effects();
    swipe_end(&mut f, base, 48.0, 0.0, -160.0 * px);
    assert_eq!(target(&f), Outcome::Home);
    // PORT: all apps closes and the desktop stays: the shell's `close_all` at home on the notice; HyperWM does
    // nothing else.
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Home)]
    );
    assert!(f.actions().is_empty());
    assert_eq!(recents(&f), None);
}

#[test]
fn along_the_edge_switches_windows_through_the_dispatch() {
    let mut f = fixture();
    let px = 1.0;
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, 30.0 * px, -px);
    swipe_move(&mut f, base, 200.0, 60.0 * px, -2.0 * px);
    assert_eq!(target(&f), Outcome::Previous);
    f.effects();
    swipe_end(&mut f, base, 400.0, 60.0 * px, -2.0 * px);
    assert_eq!(f.actions(), [Action::FocusLast]);
    assert_eq!(f.overviews.navigation.pending_dispatch, None);
    // Leftwards: the next window.
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, -60.0 * px, 0.0);
    swipe_end(&mut f, base, 300.0, -60.0 * px, 0.0);
    assert_eq!(target(&f), Outcome::Next);
    assert_eq!(f.actions(), [Action::CycleNext]);
}

#[test]
fn a_switch_with_an_overlay_open_closes_it_and_dispatches_after_260_ms() {
    let mut f = fixture();
    let px = 1.0;
    // The power menu open on another output.
    f.set_model(|model| {
        let mut other = model.monitors[0].clone();
        other.name = OTHER.to_owned();
        other.origin = Point::new(720.0, 0.0);
        other.active_workspace = -1;
        other.shell_overlay_open = true;
        model.monitors.push(other);
    });
    f.effects();
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, -60.0 * px, 0.0);
    swipe_end(&mut f, base, 300.0, -60.0 * px, 0.0);
    // PORT: the power menu closes on the notice (the shell's `close_all`).
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Next)]
    );
    assert!(f.actions().is_empty());
    assert_eq!(
        f.overviews.navigation.pending_dispatch,
        Some(Action::CycleNext)
    );
    f.advance(150);
    assert!(f.actions().is_empty(), "not yet");
    f.advance(250);
    assert_eq!(f.actions(), [Action::CycleNext]);
}

#[test]
fn the_stall_timer_pauses_a_resting_finger_after_300_ms() {
    // PORT: the stall timer is the compositor's recogniser's pause deadline (hypertk-gestures' PAUSE_TIMEOUT), which
    // calls `navigation_stall` with an update without motion.
    assert_eq!(PAUSE_TIMEOUT, std::time::Duration::from_millis(300));
    let mut f = fixture();
    let px = 1.0;
    let base = begin(&mut f, 360.0, 1275.0);
    // Far above the release distance without a pause: springs back.
    let up = -(fallback_distance(HEIGHT / px) + 40.0) * px;
    swipe_move(&mut f, base, 16.0, 0.0, up / 2.0);
    swipe_move(&mut f, base, 32.0, 0.0, up);
    assert_eq!(target(&f), Outcome::None);
    assert!(!f.overview().gesture.attached);
    // The recogniser's pause deadline, 300 ms after the last motion: paused, ever paused; the target is recents and
    // the other desks come in.
    let now = base + ms(32) + PAUSE_TIMEOUT;
    f.time = now;
    f.overviews.navigation_stall(now);
    assert_eq!(target(&f), Outcome::Recents);
    assert!(f.overview().gesture.attached);
    cancel(&mut f);
    assert_eq!(target(&f), Outcome::None);
}

#[test]
fn a_swipe_that_does_something_hides_the_keyboard_on_its_screen() {
    // PORT: the shell hides its on-screen keyboard on `Notice::Navigation` when the keyboard is on the notice's output.
    let mut f = fixture();
    let px = 1.0;
    // A swipe that springs back is not reported.
    begin(&mut f, 360.0, 1275.0);
    cancel(&mut f);
    assert!(navigation_notices(&mut f).is_empty());
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, -60.0 * px, 0.0);
    swipe_end(&mut f, base, 300.0, -60.0 * px, 0.0);
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Next)]
    );
}

#[test]
fn locked_ignores_everything_and_garbage_does_not_parse() {
    // PORT: text that does not parse cannot reach HyperWM (calls, not events); the lock part is kept.
    let mut f = fixture();
    let now = f.time;
    f.overviews.set_locked(true, now);
    begin(&mut f, 360.0, 1275.0);
    assert!(!active(&f));
    let now = f.time;
    f.overviews.set_locked(false, now);
    // A move without a begin is nothing.
    f.overviews
        .navigation_move(Point::new(0.0, -60.0), now + ms(16));
    assert_eq!(target(&f), Outcome::None);
    assert!(!active(&f));
}

#[test]
fn from_an_open_overview_a_swipe_up_closes_it() {
    let mut f = fixture();
    let px = 1.0;
    let now = f.time;
    f.overviews.toggle(Some(SCREEN), now);
    assert_eq!(recents(&f).as_deref(), Some(SCREEN));
    let base = begin(&mut f, 360.0, 1275.0);
    assert!(swipe(&f).overview_open);
    assert!(!swipe(&f).live_tile, "recents is an overlay");
    // Only past OVERVIEW_CLOSE_FRACTION of the screen's height (dp) or on an upward fling.
    let threshold = overview_close_fraction() * HEIGHT / px;
    assert!(threshold > MIN_UP_DISTANCE / 0.8, "{threshold}");
    let short = threshold * 0.8;
    swipe_move(&mut f, base, 16.0, 0.0, -short * px);
    assert_eq!(target(&f), Outcome::None, "short of it");
    swipe_end(&mut f, base, 400.0, 0.0, -short * px);
    assert_eq!(
        recents(&f).as_deref(),
        Some(SCREEN),
        "the overview stays open"
    );
    let past = threshold * 1.2;
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, 0.0, -past * px);
    assert_eq!(target(&f), Outcome::Recents);
    f.effects();
    swipe_end(&mut f, base, 400.0, 0.0, -past * px);
    assert_eq!(recents(&f), None);
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Overview)]
    );
}

#[test]
fn the_overview_distance_follows_the_overview_while_it_is_live() {
    // PORT: `OverviewGesture.length` is the overview's `drag_length()` while its phase is the gesture (the shell's
    // Binding); the shell's test set the length by hand.
    let mut f = fixture();
    let px = 1.0;
    let fallback = fallback_distance(HEIGHT / px) * px;
    let base = begin(&mut f, 360.0, 1275.0);
    assert_eq!(swipe(&f).release_distance(), fallback);
    assert_eq!(
        f.overviews.navigation.card.overview_distance, fallback,
        "length 0"
    );
    // A swipe at an ordinary pace past the pause slop: the live tile follows.
    for i in 1..=10 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, 0.0, -8.0 * i * px);
        if !swipe(&f).live_tile {
            assert_eq!(
                f.overviews.navigation.card.overview_distance, fallback,
                "the overview is held back"
            );
        }
    }
    assert!(swipe(&f).live_tile);
    let length = f.overview().drag_length();
    assert!(length > 0.0);
    assert_eq!(f.overviews.navigation.card.overview_distance, length);
    cancel(&mut f);
    assert_eq!(f.overviews.navigation.card.overview_distance, fallback);
}

#[test]
fn a_swipe_begins_updates_and_is_released_as_the_qml_singleton_does() {
    // OverviewGesture.qml: begin resets dx, up, attached and follows, then the overview of the swipe's screen begins;
    // every update sets them and the overview follows; release ends the overview's gesture only when a swipe was on.
    let mut f = fixture();
    f.overview_mut().gesture = GestureInput {
        dx: 3.0,
        up: 4.0,
        attached: true,
        follows: true,
    };
    let base = begin(&mut f, 360.0, 1275.0);
    assert_eq!(
        f.overview().gesture,
        GestureInput {
            dx: 3.0,
            up: 4.0,
            attached: true,
            follows: true
        },
        "nothing began yet"
    );
    for i in 1..=10 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, -1.2 * i, -8.0 * i);
    }
    assert!(followed(&f));
    let state = swipe(&f).tracker.state();
    assert_eq!(
        f.overview().gesture,
        GestureInput {
            dx: -12.0,
            up: 80.0,
            attached: state.ever_paused,
            follows: true
        }
    );
    swipe_end(&mut f, base, 176.0, -12.0, -80.0);
    assert!(!followed(&f), "released");
    let phase = f.overview().phase;
    // A second release without a live tile does not reach the overview.
    cancel(&mut f);
    assert_eq!(f.overview().phase, phase, "no swipe was on");
}

// HyperWM's own tests.

#[test]
fn the_notice_names_the_action_s_outcome() {
    let table = [
        (Outcome::Home, false, Some(Told::Home)),
        (Outcome::Home, true, Some(Told::Overview)),
        (Outcome::Recents, false, Some(Told::Overview)),
        (Outcome::Recents, true, Some(Told::Overview)),
        (Outcome::Previous, false, Some(Told::Previous)),
        (Outcome::Previous, true, Some(Told::Previous)),
        (Outcome::Next, false, Some(Told::Next)),
        (Outcome::Next, true, Some(Told::Next)),
        (Outcome::None, false, None),
        (Outcome::None, true, None),
    ];
    for (outcome, open, told) in table {
        assert_eq!(
            notice_outcome(outcome, overview_action(outcome, open)),
            told,
            "{outcome:?} {open}"
        );
    }
}

#[test]
fn the_constants_are_the_shells() {
    assert_eq!(DISPATCH_DELAY_MS, 260);
    assert_eq!(EXIT_MS, 220.0);
}

#[test]
fn the_tracker_measures_in_the_output_s_dp() {
    // 2 px per dp: 60 px along the edge is 30 dp, short of the 48 dp switch; 120 px is 60 dp.
    let mut f = fixture_px(2.0);
    let base = begin(&mut f, 360.0, 1275.0);
    assert_eq!(swipe(&f).px_per_dp, 2.0);
    swipe_move(&mut f, base, 16.0, 60.0, 0.0);
    assert_eq!(target(&f), Outcome::None);
    assert_eq!(swipe(&f).tracker.state().offset_dp, Vec2::new(30.0, 0.0));
    swipe_move(&mut f, base, 32.0, 120.0, 0.0);
    assert_eq!(target(&f), Outcome::Previous);
    // The finger 5 px above the edge after 10 px up: (1280 − (1275 − 10)) / 2 dp.
    swipe_move(&mut f, base, 48.0, 120.0, -10.0);
    assert_eq!(swipe(&f).tracker.state().height_above_edge_dp, 7.5);
    // The release distance: min(450, 0.6 × 640) dp = 384 dp = 768 px.
    assert_eq!(swipe(&f).release_distance(), 768.0);
    assert_eq!(swipe(&f).context().overview_distance_dp, 384.0);
    assert_eq!(swipe(&f).context().screen_height_dp, 640.0);
    cancel(&mut f);
}

#[test]
fn a_shell_overlay_or_an_open_overview_keeps_the_live_tile_out() {
    let mut f = fixture();
    f.set_model(|model| model.monitors[0].shell_overlay_open = true);
    let base = begin(&mut f, 360.0, 1275.0);
    for i in 1..=10 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, 0.0, -8.0 * i);
    }
    assert!(!swipe(&f).live_tile);
    assert!(
        !swipe(&f).held_back,
        "no live tile is wanted, none is held back"
    );
    assert!(!followed(&f));
    assert_eq!(target(&f), Outcome::Recents);
    cancel(&mut f);

    // The overview open on another output does not keep it out here.
    f.set_model(|model| {
        model.monitors[0].shell_overlay_open = false;
        let mut other = model.monitors[0].clone();
        other.name = OTHER.to_owned();
        other.origin = Point::new(720.0, 0.0);
        model.monitors.push(other);
    });
    let now = f.time;
    f.overviews.toggle(Some(OTHER), now);
    let base = begin(&mut f, 360.0, 1275.0);
    assert!(swipe(&f).wants_live_tile);
    assert!(!swipe(&f).overview_open);
    cancel(&mut f);
    let _ = base;
}

#[test]
fn a_released_live_tile_opens_the_overview_where_it_is_not_open_yet() {
    let mut f = fixture();
    let base = begin(&mut f, 360.0, 1275.0);
    for i in 1..=10 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, 0.0, -8.0 * i);
    }
    assert!(followed(&f));
    f.effects();
    swipe_end(&mut f, base, 176.0, 0.0, -80.0);
    assert_eq!(target(&f), Outcome::Recents);
    assert_eq!(recents(&f).as_deref(), Some(SCREEN));
    let phase = f.overview().phase;
    assert!(
        matches!(phase, Phase::Settling | Phase::Open),
        "the overview settles into its place: {phase:?}"
    );
    // The notice comes once, with the overview's outcome.
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Overview)]
    );
}

#[test]
fn the_delayed_switch_has_a_deadline_and_a_new_swipe_does_not_drop_it() {
    let mut f = fixture();
    f.set_model(|model| model.monitors[0].shell_overlay_open = true);
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, 60.0, 0.0);
    swipe_end(&mut f, base, 300.0, 60.0, 0.0);
    assert_eq!(target(&f), Outcome::Previous);
    assert_eq!(
        f.overviews.navigation_deadline(),
        Some(base + ms(300) + ms(DISPATCH_DELAY_MS))
    );
    assert_eq!(
        f.overviews.navigation.pending_dispatch,
        Some(Action::FocusLast)
    );
    f.overviews
        .advance_navigation(base + ms(300 + DISPATCH_DELAY_MS - 1));
    assert!(f.actions().is_empty());
    f.overviews
        .advance_navigation(base + ms(300 + DISPATCH_DELAY_MS));
    assert_eq!(f.actions(), [Action::FocusLast]);
    assert_eq!(f.overviews.navigation_deadline(), None);
    assert_eq!(f.overviews.navigation.pending_dispatch, None);
}

// Added by review-overview-behaviour: the overview's `followFinger()` was the change handler of OverviewGesture's
// `dx`, `up`, `attached` and `follows`, so a swipe's event that changes none of them does not run it.

#[test]
fn an_event_that_changes_nothing_leaves_the_desks_coming_in() {
    let mut f = fixture();
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, 0.0, -40.0);
    swipe_move(&mut f, base, 32.0, 0.0, -80.0);
    swipe_move(&mut f, base, 48.0, 0.0, -120.0);
    // Slowed down: the overview comes in, the finger has paused, the other desks come in (300 ms InOutSine).
    swipe_move(&mut f, base, 300.0, 0.0, -121.0);
    assert!(followed(&f));
    assert_eq!(
        f.overviews.navigation.overview_gesture,
        GestureInput {
            dx: 0.0,
            up: 121.0,
            attached: true,
            follows: true,
        }
    );
    assert!(f.overview().anims.attach.running());
    // The attach animation takes its start at the next frame (316 ms) and ends 300 ms later.
    f.advance(192);
    let attach = f.overview().attach;
    assert!(attach > 0.0 && attach < 1.0, "on its way: {attach}");
    // The finger rests where it was: dx, up, attached and follows stay, nothing runs `followFinger()` again.
    swipe_move(&mut f, base, 500.0, 0.0, -121.0);
    assert_eq!(f.overview().attach, attach);
    f.advance(120);
    assert!(
        !f.overview().anims.attach.running(),
        "ended at 616 ms, as it began"
    );
    assert_eq!(f.overview().attach, 1.0);
    // A stall that changes nothing either.
    f.overviews.navigation_stall(base + ms(800));
    assert!(!f.overview().anims.attach.running());
    // A move that changes `up` runs it.
    swipe_move(&mut f, base, 816.0, 0.0, -130.0);
    assert_eq!(f.overviews.navigation.overview_gesture.up, 130.0);
    assert_eq!(f.overview().gesture.up, 130.0);
}

#[test]
fn a_new_swipe_resets_the_values_and_follows_when_they_changed() {
    // `OverviewGesture.begin` resets the values before `began`: the first update of a swipe runs `followFinger()` when
    // it changes them from the reset ones, as the props' handlers did.
    let mut f = fixture();
    f.overviews.navigation.overview_gesture = GestureInput {
        dx: 5.0,
        up: 300.0,
        attached: true,
        follows: true,
    };
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, 0.0, -40.0);
    swipe_move(&mut f, base, 32.0, 0.0, -80.0);
    swipe_move(&mut f, base, 48.0, 0.0, -120.0);
    assert!(!followed(&f), "held back");
    assert_eq!(
        f.overviews.navigation.overview_gesture.up, 300.0,
        "untouched until the overview comes in"
    );
    swipe_move(&mut f, base, 300.0, 0.0, -121.0);
    assert!(followed(&f));
    assert_eq!(f.overviews.navigation.overview_gesture.up, 121.0);
    assert_eq!(f.overview().gesture.up, 121.0);
    assert!(f.overview().progress > 0.0, "followed the finger at once");
}

// The windows' flights that the swipe drives (docs/OVERVIEW.md sections 13.2 item 12, 14.4.7 and 14.6), unit
// overview2-navigation of the fleet Overview 2.
//
// The geometry, worked out by hand from section 13.2 item 10 (independently of the code under test), for the touch
// screen at 1 px per dp: the work area is (0, 24, 720, 1208), so the view is 720 × 1208 with its centre at (360, 604),
// and the selected cover fits into 50 % × 55 % of it, 360 × 664.4, keeping the window's aspect, facing the viewer in
// the middle. The drag length runs from the screen's bottom edge to that cover's bottom: `view height − cover bottom +
// the room below the work area` (1280 − 24 − 1208 = 48 px), as `transition::drag_length` of the shell.

/// The cover of `address` in whichever row it is.
fn cover<'a>(f: &'a Fixture, address: &str) -> &'a CoverState {
    f.overview()
        .rows
        .iter()
        .flat_map(|row| row.covers.iter())
        .find(|cover| cover.address == address)
        .unwrap_or_else(|| panic!("a cover of {address}"))
}

/// The view rectangle a cover's face covers now (exact for a cover that faces the viewer).
fn cover_rect(f: &Fixture, address: &str) -> Rect {
    let cover = cover(f, address);
    cover
        .transform
        .map_rect(Rect::new(0.0, 0.0, cover.face.width, cover.face.height))
}

fn assert_near(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{what}: {actual} is not {expected}"
    );
}

fn assert_rect_near(actual: Rect, expected: Rect, what: &str) {
    assert_near(actual.x, expected.x, &format!("{what}, x"));
    assert_near(actual.y, expected.y, &format!("{what}, y"));
    assert_near(actual.width, expected.width, &format!("{what}, width"));
    assert_near(actual.height, expected.height, &format!("{what}, height"));
}

/// The touch screen at 1 px per dp with workspace 1 shown and two windows side by side filling the work area: `a1` on
/// the left (focused last), `a2` on the right.
fn fixture_two() -> Fixture {
    let mut f = Fixture::new();
    let profile = touch_profile(1.0);
    f.set_model(|model| {
        model.monitors[0].profile = profile;
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN)];
        let area = profile.work_area;
        let half = Size::new(area.width / 2.0, area.height);
        let mut a1 = client("a1", 1, 0.0, 0.0, 0);
        a1.at = Point::new(area.x, area.y);
        a1.size = half;
        a1.buffer = Some(half);
        let mut a2 = client("a2", 1, 0.0, 0.0, 1);
        a2.at = Point::new(area.x + half.width, area.y);
        a2.size = half;
        a2.buffer = Some(half);
        model.windows = vec![a1, a2];
    });
    f.effects();
    f
}

#[test]
fn a_slow_swipe_ends_in_the_overview_with_the_covers_in_place() {
    // Each window is 360 × 1208 (half of the view); its face fits 360 × 664.4: scale min(360 / 360, 664.4 / 1208) =
    // 0.55, so 198 × 664.4. The selected cover (`a1`, focused last) at rest: centred at (360, 604), the rectangle
    // (360 − 99, 604 − 332.2, 198, 664.4) = (261, 271.8, 198, 664.4), its bottom at 936.2. The drag length: 1208 −
    // 936.2 + 48 = 319.8. On screen `a1` is at (0, 0, 360, 1208) in the view: its pose there is centred at
    // (180, 604), scale 360 / 198, no turn.
    const FACE: Size = Size::new(198.0, 664.4);
    const LENGTH: f64 = 319.8;
    let rest = CoverPose {
        centre: Point::new(360.0, 604.0),
        scale: 1.0,
        turn: 0.0,
    };
    let place = CoverPose {
        centre: Point::new(180.0, 604.0),
        scale: 360.0 / 198.0,
        turn: 0.0,
    };
    let mut f = fixture_two();
    let base = begin(&mut f, 360.0, 1275.0);
    // The moves of `a_slow_swipe_up_with_a_rest_opens_the_overview`: quick at first (held back), then a rest.
    let moves = [
        (16.0, 0.0, -40.0),
        (32.0, 0.0, -80.0),
        (48.0, 0.0, -120.0),
        (300.0, 0.0, -121.0),
        (600.0, 0.0, -121.0),
    ];
    for (index, &(t, dx, dy)) in moves.iter().enumerate() {
        swipe_move(&mut f, base, t, dx, dy);
        if index == 2 {
            assert!(!followed(&f), "held back: the windows stay in their places");
        }
        if index == 3 {
            assert!(followed(&f), "the windows fly with the finger");
            // The flights follow the finger's rise: progress = up / drag length (below the overview point, no
            // resistance), the poses between the places and the covers.
            let progress = 121.0 / LENGTH;
            assert_near(f.overview().progress, progress, "progress");
            assert_eq!(f.overview().resist, 0.0);
            let a1 = cover(&f, "a1");
            assert_near(a1.face.width, FACE.width, "a1's face width");
            assert_near(a1.face.height, FACE.height, "a1's face height");
            let expected = place.lerp(rest, progress);
            assert_near(a1.pose.centre.x, expected.centre.x, "a1's centre x");
            assert_near(a1.pose.centre.y, expected.centre.y, "a1's centre y");
            assert_near(a1.pose.scale, expected.scale, "a1's scale");
            assert_eq!(a1.pose.turn, 0.0, "the selected cover never turns");
            // The card's overview distance is the drag length to the selected cover's bottom.
            assert_near(
                f.overviews.navigation.card.overview_distance,
                LENGTH,
                "the card's overview distance",
            );
            // The finger paused: the rows above and below come in.
            assert!(f.overview().gesture.attached);
        }
    }
    let end = (700.0, 0.0, -121.0);
    assert_eq!(
        expected(1.0, HEIGHT, 1275.0, &moves, end, false),
        Outcome::Recents
    );
    swipe_end(&mut f, base, end.0, end.1, end.2);
    assert_eq!(recents(&f).as_deref(), Some(SCREEN));
    assert!(f.run_until(2000, |f| f.overview().phase == Phase::Open));
    f.advance(1000);
    let overview = f.overview();
    assert_eq!(overview.progress, 1.0, "settled into the overview");
    assert_eq!(overview.attach, 1.0, "the other rows are in");
    assert_eq!(overview.shift, 0.0);
    assert_eq!(overview.resist, 0.0);
    // The selected cover in the middle, facing the viewer.
    let a1 = cover(&f, "a1");
    assert_near(a1.pose.centre.x, rest.centre.x, "a1's centre x at rest");
    assert_near(a1.pose.centre.y, rest.centre.y, "a1's centre y at rest");
    assert_near(a1.pose.scale, rest.scale, "a1's scale at rest");
    assert_near(a1.pose.turn, rest.turn, "a1's turn at rest");
    assert!(a1.visible);
    assert_rect_near(
        cover_rect(&f, "a1"),
        Rect::new(261.0, 271.8, 198.0, 664.4),
        "a1 at rest",
    );
    // `a2` stands right of the middle at the same height, turned by 60° towards it (its left edge away from the
    // viewer: a negative turn) and scaled to 85 %.
    let a2 = cover(&f, "a2");
    assert!(a2.visible);
    assert!(a2.pose.centre.x > 360.0, "right of the middle");
    assert_near(a2.pose.centre.y, 604.0, "a2's centre y");
    assert_near(a2.pose.scale, 0.85, "a2's scale");
    assert_near(a2.pose.turn, -(60.0_f64.to_radians()), "a2's turn");
    assert_eq!(f.overview().selected_window().as_deref(), Some("a1"));
}

#[test]
fn the_card_s_overview_distance_is_the_selected_cover_s_bottom_while_the_windows_fly() {
    // One window filling the work area, 720 × 1208: its face fits 360 × 664.4 at scale min(0.5, 0.55) = 0.5, so
    // 360 × 604, centred at (360, 604): its bottom at 906. The drag length: 1208 − 906 + 48 = 350 (the fallback
    // distance, min(450, 0.6 × 1280) = 450, is another number).
    let mut f = fixture();
    let base = begin(&mut f, 360.0, 1275.0);
    assert_eq!(f.overviews.navigation.card.overview_distance, 450.0);
    for i in 1..=10 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, 0.0, -8.0 * i);
    }
    assert!(followed(&f));
    assert_near(
        f.overviews.navigation.card.overview_distance,
        350.0,
        "1 px per dp",
    );
    assert_near(f.overview().drag_length(), 350.0, "the drag length");
    // Up 80 of 350: the progress.
    assert_near(f.overview().progress, 80.0 / 350.0, "progress");
    cancel(&mut f);
    assert_eq!(f.overviews.navigation.card.overview_distance, 450.0);

    // At 2 px per dp the work area is (0, 48, 720, 1280 − 144 = 1136): the window 720 × 1136 fits 360 × 624.8 at
    // scale min(0.5, 0.55) = 0.5, so 360 × 568 centred at (360, 568), its bottom at 852; the room below the work area
    // is 1280 − 48 − 1136 = 96: 1136 − 852 + 96 = 380.
    let mut f = fixture_px(2.0);
    let base = begin(&mut f, 360.0, 1275.0);
    // The same pace in dp: 16 px (8 dp) every 16 ms.
    for i in 1..=10 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, 0.0, -16.0 * i);
    }
    assert!(followed(&f));
    assert_near(
        f.overviews.navigation.card.overview_distance,
        380.0,
        "2 px per dp",
    );
    cancel(&mut f);
}

#[test]
fn a_quick_swipe_goes_home_and_the_windows_stay_in_their_places() {
    let mut f = fixture_two();
    let base = begin(&mut f, 360.0, 1275.0);
    let moves = [(16.0, 0.0, -30.0), (32.0, 0.0, -90.0)];
    for &(t, dx, dy) in &moves {
        swipe_move(&mut f, base, t, dx, dy);
        assert!(swipe(&f).held_back);
        assert!(!f.overview().shown(), "no window flies");
    }
    let end = (48.0, 0.0, -160.0);
    assert_eq!(
        expected(1.0, HEIGHT, 1275.0, &moves, end, false),
        Outcome::Home
    );
    f.effects();
    swipe_end(&mut f, base, end.0, end.1, end.2);
    assert_eq!(target(&f), Outcome::Home);
    assert_eq!(f.overview().phase, Phase::Closed);
    assert!(!f.overview().shown());
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Home)]
    );
    assert!(f.actions().is_empty());
    assert_eq!(recents(&f), None);
}

#[test]
fn flying_windows_flung_up_go_home_and_the_overview_fades_out() {
    let mut f = fixture_two();
    let base = begin(&mut f, 360.0, 1275.0);
    // At an ordinary pace past the pause slop (the flights come in, the finger never pauses), then a fling up: a
    // quick swipe up that never paused goes home.
    let mut moves: Vec<(f64, f64, f64)> = (1..=10)
        .map(|i| {
            let i = f64::from(i);
            (i * 16.0, 0.0, -8.0 * i)
        })
        .collect();
    moves.extend([(176.0, 0.0, -160.0), (192.0, 0.0, -240.0)]);
    for &(t, dx, dy) in &moves {
        swipe_move(&mut f, base, t, dx, dy);
    }
    assert!(followed(&f));
    assert!(!f.overview().gesture.attached, "never paused");
    let end = (208.0, 0.0, -320.0);
    assert_eq!(
        expected(1.0, HEIGHT, 1275.0, &moves, end, false),
        Outcome::Home
    );
    f.effects();
    swipe_end(&mut f, base, end.0, end.1, end.2);
    // The overview goes home (`go_home`): it shrinks and fades out after the shell's home has come in.
    assert_eq!(f.overview().phase, Phase::Homing);
    assert_eq!(recents(&f), None);
    assert_eq!(
        navigation_notices(&mut f),
        [(SCREEN.to_owned(), Told::Home)]
    );
    assert!(f.actions().is_empty());
    assert!(f.run_until(2000, |f| !f.overview().shown()));
    assert_eq!(f.overview().phase, Phase::Closed);
}

#[test]
fn along_the_edge_switches_windows_and_no_window_flies() {
    let mut f = fixture_two();
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, 30.0, -1.0);
    swipe_move(&mut f, base, 200.0, 60.0, -2.0);
    assert_eq!(target(&f), Outcome::Previous);
    assert!(!f.overview().shown());
    f.effects();
    swipe_end(&mut f, base, 400.0, 60.0, -2.0);
    assert_eq!(
        f.effects(),
        [
            Effect::Action(Action::FocusLast),
            Effect::Notice(Notice::Navigation {
                output: SCREEN.to_owned(),
                outcome: Told::Previous
            })
        ]
    );
    assert_eq!(f.overview().phase, Phase::Closed);
    assert!(!f.overview().shown());
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16.0, -60.0, 0.0);
    swipe_end(&mut f, base, 300.0, -60.0, 0.0);
    assert_eq!(
        f.effects(),
        [
            Effect::Action(Action::CycleNext),
            Effect::Notice(Notice::Navigation {
                output: SCREEN.to_owned(),
                outcome: Told::Next
            })
        ]
    );
    assert!(!f.overview().shown());
}

#[test]
fn the_rows_above_and_below_come_in_with_the_attach_progress() {
    // Workspaces 1 (shown) and 2 with a window each: the desks stand highest number first, so desk 2 is row 0 and
    // desk 1, the running desk, row 1 (above it); while the windows fly, desk 2's row is below the anchor row.
    let mut f = Fixture::new();
    let profile = touch_profile(1.0);
    f.set_model(|model| {
        model.monitors[0].profile = profile;
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN), workspace(2, SCREEN)];
        let area = profile.work_area;
        let mut a1 = client("a1", 1, 0.0, 0.0, 0);
        a1.at = Point::new(area.x, area.y);
        a1.size = area.size();
        a1.buffer = Some(area.size());
        let mut b1 = client("b1", 2, 0.0, 0.0, 1);
        b1.at = Point::new(area.x, area.y);
        b1.size = area.size();
        b1.buffer = Some(area.size());
        model.windows = vec![a1, b1];
    });
    f.effects();
    let base = begin(&mut f, 360.0, 1275.0);
    // At an ordinary pace past the pause slop: the flights follow, the finger has never paused. Up 45 × 8 = 360 px,
    // past the drag length (a window filling the work area: its cover 360 × 604 centred at (360, 604), its bottom at
    // 906; 1208 − 906 + 48 = 350): the windows are on their covers (progress 1).
    for i in 1..=45 {
        let i = f64::from(i);
        swipe_move(&mut f, base, i * 16.0, 0.0, -8.0 * i);
    }
    assert!(followed(&f));
    assert!(!f.overview().gesture.attached);
    assert_eq!(f.overview().attach, 0.0);
    assert_eq!(f.overview().progress, 1.0);
    // Not attached, the row below is out of sight beyond the view's bottom edge (1208).
    let below = cover_rect(&f, "b1");
    assert!(below.y >= 1208.0 - 1e-6, "out of sight: {below:?}");
    // The recogniser's pause deadline, 300 ms after the last motion: ever paused, the rows come in (300 ms InOutSine
    // from the next frame) and stay.
    let now = base + ms(45 * 16) + PAUSE_TIMEOUT;
    f.time = now;
    f.overviews.navigation_stall(now);
    assert!(f.overview().gesture.attached);
    assert!(f.overview().anims.attach.running());
    f.advance(400);
    assert_eq!(f.overview().attach, 1.0);
    assert!(followed(&f), "still following the finger");
    let below = cover_rect(&f, "b1");
    assert!(below.y < 1208.0, "the row below shows in part: {below:?}");
    cancel(&mut f);
}
