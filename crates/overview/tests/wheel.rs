// HyperWM: tests of the overview's wheel (docs/OVERVIEW.md section 1 item 6, section 13.2
// items 4 and 6, section 14.4.5): the two axes each summed on their own (one step per 120 units, the sum restarted
// when the direction changes, one step per event at most), the 150 ms guard of each axis, the ends, Shift, a tilted
// wheel, two fingers and continuous scrolling, natural scrolling, and the entry point. Written for HyperWM, not from
// hyper-shell's `wheel_step` (GNOME's behaviour). Expected values come from those sections and the fixture
// (tests/support/mod.rs). Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::geometry::Point;
use hyperwm_overview::input::{Modifiers, PIXELS_TO_V120, WheelInput, WheelSource, WheelUnits};
use hyperwm_overview::overview::Phase;

use support::input::{open_desks, open_three};
use support::{Fixture, SCREEN, ms};

fn input(source: WheelSource, v120: (f64, f64), delta: (f64, f64)) -> WheelInput {
    WheelInput {
        source,
        v120: Point::new(v120.0, v120.1),
        delta: Point::new(delta.0, delta.1),
        inverted: false,
        modifiers: Modifiers::default(),
    }
}

#[test]
fn a_notch_up_selects_the_desk_above_and_down_the_desk_below_down_to_the_add_desk_row() {
    // Rows: 0 workspace 3, 1 workspace 2 (running, selected), 2 workspace 1, −1 the add-desk row.
    let mut f = open_desks(3, 2);
    f.wheel(120.0, 0.0);
    assert_eq!(f.overview().selected_row(), 2);
    assert_eq!(f.overview().rows_scroll.target, 2.0);
    for expected in [1, 0, -1] {
        f.pass(150);
        f.wheel(-120.0, 0.0);
        assert_eq!(f.overview().selected_row(), expected);
    }
    // The selection is the overview's own: no workspace is focused.
    assert!(f.actions().is_empty());
    assert_eq!(f.overview().phase, Phase::Open);
}

#[test]
fn units_sum_while_the_direction_stays_and_start_over_when_it_changes() {
    let mut f = open_desks(3, 2);
    // 60 + 59 = 119: no step; one more unit makes 120.
    f.wheel(60.0, 0.0);
    f.wheel(59.0, 0.0);
    assert_eq!(f.overview().selected_row(), 1);
    assert_eq!(f.overview().wheel_rows.sum, 119.0);
    f.wheel(1.0, 0.0);
    assert_eq!(f.overview().selected_row(), 2);
    assert_eq!(
        f.overview().wheel_rows.sum,
        0.0,
        "the sum starts over after a step"
    );
    // The other way: 100 down is summed afresh, 30 up starts over at 30, 100 down at 100.
    f.pass(150);
    f.wheel(-100.0, 0.0);
    assert_eq!(f.overview().wheel_rows.sum, 100.0);
    assert_eq!(f.overview().wheel_rows.direction, -1);
    f.wheel(30.0, 0.0);
    assert_eq!(f.overview().wheel_rows.sum, 30.0);
    assert_eq!(f.overview().wheel_rows.direction, 1);
    f.wheel(-100.0, 0.0);
    assert_eq!(f.overview().wheel_rows.sum, 100.0);
    assert_eq!(f.overview().selected_row(), 2, "no step yet");
    f.wheel(-20.0, 0.0);
    assert_eq!(f.overview().selected_row(), 1);
}

#[test]
fn one_event_steps_once_at_most_and_the_guard_drops_what_comes_in_it() {
    let mut f = open_desks(3, 2);
    // 360 units in one event: one step, the rest dropped with the sum.
    f.wheel(-360.0, 0.0);
    assert_eq!(f.overview().selected_row(), 0);
    assert_eq!(f.overview().wheel_rows.sum, 0.0);
    assert_eq!(
        f.overview().timers.wheel_guard.deadline(),
        Some(f.time + ms(150))
    );
    // Within 150 ms the units are dropped, not summed.
    f.pass(100);
    f.wheel(-120.0, 0.0);
    assert_eq!(f.overview().selected_row(), 0);
    assert_eq!(f.overview().wheel_rows.sum, 0.0);
    // At 150 ms the guard is over (its timer fires on the frame; an event at its deadline counts before it too).
    f.pass(50);
    f.wheel(-120.0, 0.0);
    assert_eq!(f.overview().selected_row(), -1);
    // The guard's timer ends on the clock.
    f.advance(160);
    assert!(!f.overview().timers.wheel_guard.running());
}

#[test]
fn a_step_past_either_end_does_nothing_and_starts_no_guard() {
    let mut f = open_desks(3, 1);
    // Workspace 1 is the top row (2).
    assert_eq!(f.overview().selected_row(), 2);
    f.wheel(120.0, 0.0);
    assert_eq!(f.overview().selected_row(), 2);
    assert!(!f.overview().timers.wheel_guard.running());
    assert_eq!(f.overview().rows_scroll.target, 2.0);
    // So a notch down right after it counts.
    f.wheel(-120.0, 0.0);
    assert_eq!(f.overview().selected_row(), 1);
    // The covers' axis: one window, nowhere to go either way, no guard.
    f.pass(150);
    f.wheel(0.0, 120.0);
    f.wheel(0.0, -120.0);
    assert!(!f.overview().timers.cover_wheel_guard.running());
    assert_eq!(f.overview().selected_window().as_deref(), Some("a2"));
}

#[test]
fn the_horizontal_axis_walks_the_selected_row_s_windows_with_its_own_sum_and_guard() {
    let mut f = open_three();
    // Left (positive) is the window on the left: w1 → w0.
    f.wheel(0.0, 120.0);
    assert_eq!(f.selection(), (1, "w0".to_owned()));
    assert_eq!(
        f.overview().timers.cover_wheel_guard.deadline(),
        Some(f.time + ms(150))
    );
    // The rows' axis has its own guard: a notch down still counts at once, and the covers' guard still drops.
    f.wheel(-120.0, -120.0);
    assert_eq!(f.overview().selected_row(), 0);
    assert!(f.overview().timers.wheel_guard.running());
    // Back up, and right twice once the guards are over: w0 → w1 → w2.
    f.pass(150);
    f.wheel(120.0, 0.0);
    assert_eq!(
        f.selection(),
        (1, "w0".to_owned()),
        "the row keeps its selected window"
    );
    f.wheel(0.0, -60.0);
    f.wheel(0.0, -60.0);
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    f.pass(150);
    f.wheel(0.0, -120.0);
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    f.pass(150);
    f.wheel(0.0, -120.0);
    assert_eq!(f.selection(), (1, "w2".to_owned()), "past the end nothing");
    assert!(f.actions().is_empty());
}

#[test]
fn zero_and_nan_units_and_an_overview_that_is_not_open_do_nothing() {
    let mut f = open_desks(3, 2);
    f.wheel(0.0, 0.0);
    f.wheel(f64::NAN, f64::NAN);
    f.wheel(f64::INFINITY, f64::NEG_INFINITY);
    assert_eq!(f.overview().selected_row(), 1);
    assert_eq!(f.overview().wheel_rows, Default::default());
    assert_eq!(f.overview().wheel_covers, Default::default());
    // Closed, or opening: nothing.
    let mut g = Fixture::new();
    g.populate(3, 2);
    g.wheel(120.0, 0.0);
    assert_eq!(g.overview().wheel_rows, Default::default());
    let now = g.time;
    g.overviews.toggle(Some(SCREEN), now);
    assert_eq!(g.overview().phase, Phase::Opening);
    g.wheel(120.0, 0.0);
    assert_eq!(g.overview().wheel_rows, Default::default());
}

#[test]
fn a_wheel_and_a_tilt_give_their_high_resolution_units_up_and_left_positive() {
    // libinput's v120 is positive down and right; the overview's axes are positive up and left.
    let wheel = input(WheelSource::Wheel, (0.0, -120.0), (0.0, -15.0));
    assert_eq!(
        wheel.axes(),
        WheelUnits {
            rows: 120.0,
            covers: 0.0
        }
    );
    let tilt = input(WheelSource::WheelTilt, (120.0, 0.0), (15.0, 0.0));
    assert_eq!(
        tilt.axes(),
        WheelUnits {
            rows: 0.0,
            covers: -120.0
        }
    );
    let horizontal = input(WheelSource::Wheel, (-240.0, 0.0), (0.0, 0.0));
    assert_eq!(
        horizontal.axes(),
        WheelUnits {
            rows: 0.0,
            covers: 240.0
        }
    );
}

#[test]
fn two_fingers_and_continuous_scrolling_count_their_pixels_times_12() {
    let fingers = input(WheelSource::Finger, (0.0, 0.0), (0.0, 10.0));
    assert_eq!(
        fingers.axes(),
        WheelUnits {
            rows: -10.0 * PIXELS_TO_V120,
            covers: 0.0
        }
    );
    assert_eq!(PIXELS_TO_V120, 12.0);
    let sideways = input(WheelSource::Finger, (0.0, 0.0), (-5.0, 0.0));
    assert_eq!(
        sideways.axes(),
        WheelUnits {
            rows: 0.0,
            covers: 60.0
        }
    );
    let continuous = input(WheelSource::Continuous, (0.0, 0.0), (2.5, -2.5));
    assert_eq!(
        continuous.axes(),
        WheelUnits {
            rows: 30.0,
            covers: -30.0
        }
    );
}

#[test]
fn shift_turns_the_vertical_wheel_to_the_windows() {
    let mut up = input(WheelSource::Wheel, (0.0, -120.0), (0.0, -15.0));
    up.modifiers.shift = true;
    assert_eq!(
        up.axes(),
        WheelUnits {
            rows: 0.0,
            covers: 120.0
        }
    );
    let mut fingers = input(WheelSource::Finger, (0.0, 0.0), (0.0, 10.0));
    fingers.modifiers.shift = true;
    assert_eq!(
        fingers.axes(),
        WheelUnits {
            rows: 0.0,
            covers: -120.0
        }
    );
    // Other modifiers change nothing.
    let mut ctrl = input(WheelSource::Wheel, (0.0, -120.0), (0.0, 0.0));
    ctrl.modifiers.ctrl = true;
    ctrl.modifiers.alt = true;
    ctrl.modifiers.logo = true;
    assert_eq!(
        ctrl.axes(),
        WheelUnits {
            rows: 120.0,
            covers: 0.0
        }
    );
}

#[test]
fn natural_scrolling_reverses_the_wheel_as_its_deltas_already_carry_it() {
    // Docs/OVERVIEW.md section 13.2 item 4: with natural scrolling a turn of the wheel upwards arrives inverted
    // (positive v120, `inverted` set) and goes to the desk below, as it scrolls the other way elsewhere.
    let mut natural = input(WheelSource::Wheel, (0.0, 120.0), (0.0, 15.0));
    natural.inverted = true;
    assert_eq!(
        natural.axes(),
        WheelUnits {
            rows: -120.0,
            covers: 0.0
        }
    );
    let mut fingers = input(WheelSource::Finger, (0.0, 0.0), (-4.0, 0.0));
    fingers.inverted = true;
    assert_eq!(
        fingers.axes(),
        WheelUnits {
            rows: 0.0,
            covers: 48.0
        }
    );
}

#[test]
fn the_entry_point_takes_every_scroll_while_the_overview_shows() {
    let mut f = Fixture::new();
    f.populate(3, 2);
    let up = input(WheelSource::Wheel, (0.0, -120.0), (0.0, -15.0));
    let now = f.time;
    assert!(!f.overviews.wheel(SCREEN, up, now), "closed");
    f.open();
    let now = f.time;
    assert!(f.overviews.wheel(SCREEN, up, now));
    assert_eq!(f.overview().selected_row(), 2);
    // Shift with the wheel through the entry point: the windows' axis (one window: nothing moves, but it is taken).
    let mut shifted = input(WheelSource::Wheel, (0.0, 120.0), (0.0, 15.0));
    shifted.modifiers.shift = true;
    assert!(f.overviews.wheel(SCREEN, shifted, now));
    assert_eq!(f.overview().selected_row(), 2);
    // Locked: nothing.
    f.overviews.shared.locked = true;
    assert!(!f.overviews.wheel(SCREEN, up, now));
}
