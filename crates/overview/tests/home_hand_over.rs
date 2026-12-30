// HyperWM (fleet Picture and tools, unit hidden-windows): the overview's part of HyperWM's
// home (docs/HOME.md sections 2.1, 2.4 and 7): the hand-over at the Home outcome, where the compositor sends the
// windows under the desktop from where the flights carried them instead of the overview shrinking the running desk,
// and a swipe from home that brings no flights in. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt
// and NOTICE.
//
// Expected values come from docs/HOME.md, the flights' definition (docs/OVERVIEW.md section 13.2 item 12: at progress 0
// a window is at its place on screen) and the shell fixture's work area, never from running the code under test.

mod support;

use hypertk_gestures::NavigationOutcome;
use hyperwm_overview::geometry::Point;
use hyperwm_overview::overview::{GestureInput, Phase};

use support::{AREA, Fixture, SCREEN};

fn update(f: &mut Fixture, dx: f64, up: f64, attached: bool, follows: bool) {
    let now = f.time;
    f.overviews.with_output(SCREEN, now, |o, cx| {
        o.gesture = GestureInput {
            dx,
            up,
            attached,
            follows,
        };
        o.follow_finger(cx);
    });
}

fn begin(f: &mut Fixture) {
    let now = f.time;
    f.overviews
        .with_output(SCREEN, now, |o, cx| o.begin_gesture(cx));
}

fn release(f: &mut Fixture, outcome: NavigationOutcome, velocity: f64) {
    let now = f.time;
    f.overviews
        .with_output(SCREEN, now, |o, cx| o.end_gesture(cx, outcome, velocity));
}

#[test]
fn with_the_hand_over_a_swipe_home_leaves_the_windows_where_the_flights_are_and_hides_at_once() {
    let mut f = Fixture::new();
    f.overviews.shared.home_hand_over = true;
    f.populate(2, 1);
    begin(&mut f);
    // The finger has not risen: the flights are at progress 0, every window at its place on screen.
    update(&mut f, 0.0, 0.0, false, true);
    release(&mut f, NavigationOutcome::Home, 3.0);

    // No shrink and no fade: hidden at once.
    assert_eq!(f.overview().phase, Phase::Closed);
    assert_eq!(f.overview().progress, 0.0);
    assert!(!f.overview().shown());

    // The running desk's window (workspace 1: `a1`, at the work area's origin with half its size), output-local.
    let from = &f.overviews.shared.home_from;
    assert_eq!(from.len(), 1);
    assert_eq!(from[0].0, SCREEN);
    let windows = &from[0].1;
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].0, "a1");
    let r = windows[0].1;
    let expect = (AREA.x, AREA.y, AREA.width / 2.0, AREA.height / 2.0);
    assert!((r.x - expect.0).abs() < 1e-6, "{r:?}");
    assert!((r.y - expect.1).abs() < 1e-6, "{r:?}");
    assert!((r.width - expect.2).abs() < 1e-6, "{r:?}");
    assert!((r.height - expect.3).abs() < 1e-6, "{r:?}");
}

#[test]
fn without_the_hand_over_go_home_is_the_shells() {
    let mut f = Fixture::new();
    assert!(!f.overviews.shared.home_hand_over);
    f.populate(2, 1);
    begin(&mut f);
    update(&mut f, 0.0, 0.0, false, true);
    release(&mut f, NavigationOutcome::Home, 3.0);
    assert_eq!(f.overview().phase, Phase::Homing);
    assert!(f.overviews.shared.home_from.is_empty());
}

#[test]
fn a_swipe_from_home_brings_no_flights_in() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.set_model(|model| model.monitors[0].home = true);
    assert!(f.overview().home);
    let now = f.time;
    f.overviews
        .navigation_begin(SCREEN, Point::new(640.0, 719.0), now);
    let swipe = f.overviews.navigation.swipe.as_ref().expect("a swipe");
    assert!(!swipe.wants_live_tile);

    // Not home: the windows' flights may come in.
    f.set_model(|model| model.monitors[0].home = false);
    let now = f.time;
    f.overviews
        .navigation_begin(SCREEN, Point::new(640.0, 719.0), now);
    let swipe = f.overviews.navigation.swipe.as_ref().expect("a swipe");
    assert!(swipe.wants_live_tile);
}
