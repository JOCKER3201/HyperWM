// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/recents/transition.rs (tests: `drag_length_and_progress`, `settle_to_the_overview`,
//   `settle_back`, `fling_settles_faster`, `atomic_opening`, `shift_goes_past_the_overview`,
//   `resistance_moves_up_and_shrinks_slowly`, `resisted_rect`)
//   crates/hyper-shell-logic/src/test_util.rs (the comparisons, in tests/qt_numbers)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the tests after `resisted_rect` are HyperWM's own, with expected values worked out from the shell's formulas
// (recents-spec.md section 4) outside the code under test, never from running it. The live tile's tests of `place` are
// removed with it (docs/OVERVIEW.md section 14: the windows' flights replace it).
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14.

mod qt_numbers;

use hyperwm_overview::geometry::{Rect, Size};
use hyperwm_overview::js::round;
use hyperwm_overview::transition::{self, Easing, Settle, Target};
use qt_numbers::{assert_close, assert_fuzzy};

// How the overview comes and goes: the drag length, the shift and the resistance past the overview point, and the
// settling once the finger lifts.

fn assert_rect(actual: Rect, expected: Rect) {
    assert_close(actual.x, expected.x);
    assert_close(actual.y, expected.y);
    assert_close(actual.width, expected.width);
    assert_close(actual.height, expected.height);
}

#[test]
fn drag_length_and_progress() {
    // From the screen's bottom edge (40 below the view) to the tile's bottom.
    assert_close(transition::drag_length(600.0, 510.0, 40.0), 130.0);
    assert_close(transition::swipe_progress(65.0, 130.0), 0.5);
    assert_close(transition::swipe_progress(400.0, 130.0), 1.0);
    assert_close(transition::swipe_progress(-10.0, 130.0), 0.0);
}

#[test]
fn settle_to_the_overview() {
    // Lifted slowly half way: the rest of the way at most MAX_SWIPE_DURATION, overshooting into the carousel.
    let carousel = transition::settle(Target::Recents, 0.5, 0.0, 300.0, false, false, Some(1.0));
    assert_close(carousel.to, 1.0);
    assert_close(
        carousel.duration,
        350.0_f64.min(round(0.5 * 350.0 * transition::SWIPE_DURATION_MULTIPLIER)),
    );
    assert_eq!(carousel.easing, Easing::Overshoot);
    // On a large screen, the grid's accelerate-decelerate.
    assert_eq!(
        transition::settle(Target::Recents, 0.5, 0.0, 300.0, true, false, Some(1.0)).easing,
        Easing::AccelerateDecelerate
    );
}

#[test]
fn settle_back() {
    // Any other outcome takes the desk back to the screen, decelerating.
    let back = transition::settle(Target::Previous, 0.2, 0.0, 300.0, false, false, Some(1.0));
    assert_close(back.to, 0.0);
    assert_eq!(back.easing, Easing::Decelerate);
    assert_close(
        back.duration,
        round(0.2 * 350.0 * transition::SWIPE_DURATION_MULTIPLIER),
    );
    assert_close(
        transition::settle(Target::None, 0.9, 0.0, 300.0, true, false, Some(1.0)).duration,
        350.0,
    );
}

#[test]
fn fling_settles_faster() {
    // 2 dp/ms up, 150 px left to go: twice the time the fling takes, 150 ms.
    assert_close(
        transition::settle(Target::Recents, 0.5, 2.0, 300.0, false, false, Some(1.0)).duration,
        150.0,
    );
}

#[test]
fn atomic_opening() {
    // From a key or a command: RECENTS_ATOMIC_LAUNCHING_DURATION with the emphasized curve.
    assert_eq!(
        transition::settle(Target::Recents, 0.0, 0.0, 300.0, false, true, Some(1.0)),
        Settle {
            to: 1.0,
            duration: 500.0,
            easing: Easing::Emphasized
        }
    );
}

// Past the overview the finger goes on to the top of the screen, and the overview follows it with resistance.
#[test]
fn shift_goes_past_the_overview() {
    assert_close(transition::max_shift(1080.0, 180.0), 6.0);
    assert_close(transition::max_shift(100.0, 180.0), 1.0);
    assert_close(transition::swipe_shift(360.0, 180.0, 6.0), 2.0);
    assert_close(transition::swipe_shift(5000.0, 180.0, 6.0), 6.0);
    assert_close(transition::swipe_shift(-5.0, 180.0, 6.0), 0.0);
    assert_close(transition::resist_fraction(1.0, 6.0), 0.0);
    assert_close(transition::resist_fraction(3.5, 6.0), 0.5);
    assert_close(transition::resist_fraction(6.0, 6.0), 1.0);
}

#[test]
fn resistance_moves_up_and_shrinks_slowly() {
    let anchor = Rect::new(300.0, 150.0, 1260.0, 720.0);
    let view = Size::new(1800.0, 1030.0);
    let none = transition::resistance(0.0, &anchor, &view, 180.0, true);
    assert_close(none.scale, 1.0);
    assert_close(none.translate_y, 0.0);
    let half = transition::resistance(0.5, &anchor, &view, 180.0, true);
    let end = transition::resistance(1.0, &anchor, &view, 180.0, true);
    // It goes up in step with the finger, so that the tile shrunk to 0.7 touches the top at the end.
    assert_fuzzy(end.translate_y, -(150.0 + 360.0 - 720.0 * 0.7 / 2.0), 1e-6);
    assert_fuzzy(half.translate_y, end.translate_y / 2.0, 1e-6);
    // It shrinks, never below 0.7 on a large screen, and is there before the end (stopping at the top).
    assert!(half.scale < 1.0);
    assert!(half.scale >= 0.7 - 1e-9);
    assert_fuzzy(end.scale, 0.7, 1e-9);
    // A phone resists later and further, down to half.
    assert!(transition::resistance(1.0, &anchor, &view, 180.0, false).scale >= 0.5 - 1e-9);
}

#[test]
fn resisted_rect() {
    let anchor = Rect::new(100.0, 100.0, 200.0, 100.0);
    let same = transition::Resistance {
        scale: 1.0,
        translate_y: 0.0,
    };
    assert_rect(transition::resisted(&anchor, &anchor, &same), anchor);
    let effect = transition::Resistance {
        scale: 0.5,
        translate_y: -20.0,
    };
    assert_rect(
        transition::resisted(&anchor, &anchor, &effect),
        Rect::new(150.0, 105.0, 100.0, 50.0),
    );
}

// ---------------------------------------------------------------------------------------------------------------
// HyperWM's own tests.

#[test]
fn the_constants_are_launcher3s() {
    assert_eq!(transition::MAX_SWIPE_DURATION, 350.0);
    assert_eq!(transition::ATOMIC_DURATION, 500.0);
    assert_eq!(transition::ATTACH_DURATION, 300.0);
    assert_eq!(transition::MIN_PROGRESS_FOR_OVERVIEW, 0.7);
    assert_eq!(transition::FLING_SPEED, 0.5);
    assert_eq!(transition::LAUNCH_DURATION, 336.0);
    // min(1/0.7, 1/0.3) = 1.428571...
    assert_fuzzy(
        transition::SWIPE_DURATION_MULTIPLIER,
        1.428_571_428_571_428_6,
        1e-15,
    );
    assert_eq!(
        transition::EMPHASIZED,
        [
            0.05, 0.0, 0.133333, 0.06, 0.166666, 0.4, 0.208333, 0.82, 0.25, 1.0, 1.0, 1.0
        ]
    );
    assert_eq!(
        transition::RESIST_PHONE,
        transition::ResistParams {
            start_resist: 0.75,
            max_resist: 0.5,
            translation: 1.0,
            stop_at_top: false
        }
    );
    assert_eq!(
        transition::RESIST_LARGE,
        transition::ResistParams {
            start_resist: 1.0,
            max_resist: 0.7,
            translation: 1.0,
            stop_at_top: true
        }
    );
}

#[test]
fn clamp_and_lerp_are_the_javascript_helpers() {
    assert_eq!(transition::clamp(5.0, 0.0, 1.0), 1.0);
    assert_eq!(transition::clamp(-5.0, 0.0, 1.0), 0.0);
    assert_eq!(transition::clamp(0.25, 0.0, 1.0), 0.25);
    // `Math.max(low, Math.min(high, value))`: the low bound wins when the bounds cross.
    assert_eq!(transition::clamp(0.5, 1.0, 0.0), 1.0);
    assert_eq!(transition::lerp(10.0, 20.0, 0.25), 12.5);
    assert_eq!(transition::lerp(10.0, 20.0, 0.0), 10.0);
    assert_eq!(transition::lerp(10.0, 20.0, 1.0), 20.0);
    // It extrapolates (an overshooting settle passes 1).
    assert_eq!(transition::lerp(10.0, 20.0, 1.5), 25.0);
    assert_eq!(transition::lerp(20.0, 10.0, 0.5), 15.0);
}

#[test]
fn the_drag_length_is_at_least_one_and_ignores_a_negative_inset() {
    assert_eq!(transition::drag_length(100.0, 100.0, 0.0), 1.0);
    assert_eq!(transition::drag_length(100.0, 150.0, 20.0), 1.0);
    // A negative inset counts as none: 600 - 510 = 90.
    assert_eq!(transition::drag_length(600.0, 510.0, -30.0), 90.0);
    assert_eq!(transition::drag_length(600.0, 510.0, 0.0), 90.0);
}

#[test]
fn progress_and_shift_divide_by_at_least_one() {
    // A zero length is length 1.
    assert_eq!(transition::swipe_progress(0.5, 0.0), 0.5);
    assert_eq!(transition::swipe_progress(7.0, -3.0), 1.0);
    assert_eq!(transition::max_shift(720.0, 0.0), 720.0);
    assert_eq!(transition::max_shift(720.0, 360.0), 2.0);
    assert_eq!(transition::swipe_shift(2.5, 0.0, 6.0), 2.5);
    // A maximum below 1 counts as 1.
    assert_eq!(transition::swipe_shift(500.0, 100.0, 0.5), 1.0);
    assert_eq!(transition::swipe_shift(50.0, 100.0, 0.5), 0.5);
}

#[test]
fn resisting_starts_past_the_overview_and_needs_room_to_go() {
    assert_eq!(transition::resist_fraction(0.0, 6.0), 0.0);
    assert_eq!(transition::resist_fraction(0.99, 6.0), 0.0);
    assert_fuzzy(transition::resist_fraction(1.5, 6.0), 0.1, 1e-12);
    assert_eq!(transition::resist_fraction(9.0, 6.0), 1.0);
    // With no room past the overview (the maximum is 1) there is no resistance.
    assert_eq!(transition::resist_fraction(1.5, 1.0), 0.0);
    assert_eq!(transition::resist_fraction(3.0, 0.5), 0.0);
}

// The anchor (300, 150, 1260, 720) in a 1800 x 1030 view with a drag length of 180: the scale the overview would come
// to at the top of the screen is 1 - ((1030/720 - 1)/180) (150 + 720) = -1.0810185...; solved outside the code.
#[test]
fn resistance_numbers_on_a_large_screen_and_a_phone() {
    let anchor = Rect::new(300.0, 150.0, 1260.0, 720.0);
    let view = Size::new(1800.0, 1030.0);
    let at = |fraction, large| transition::resistance(fraction, &anchor, &view, 180.0, large);
    // Large: start 1.0 (no resisting before the stop), max 0.7, the stop at 1 - 150/258 of the way.
    let r = at(0.1, true);
    assert_fuzzy(r.scale, 0.873_787_037_037, 1e-9);
    assert_fuzzy(r.translate_y, -25.8, 1e-9);
    let r = at(0.5, true);
    assert_fuzzy(r.scale, 0.7, 1e-9);
    assert_fuzzy(r.translate_y, -129.0, 1e-9);
    let r = at(1.0, true);
    assert_fuzzy(r.scale, 0.7, 1e-9);
    assert_fuzzy(r.translate_y, -258.0, 1e-9);
    // Phone: starts at 0.75, down to 0.5, with the translation to the top of the view.
    let r = at(0.1, false);
    assert_fuzzy(r.scale, 0.791_898_148_148, 1e-9);
    assert_fuzzy(r.translate_y, -33.0, 1e-9);
    let r = at(0.5, false);
    assert_fuzzy(r.scale, 0.580_732_134_267, 1e-9);
    assert_fuzzy(r.translate_y, -165.0, 1e-9);
    let r = at(1.0, false);
    assert_fuzzy(r.scale, 0.5, 1e-9);
    assert_fuzzy(r.translate_y, -330.0, 1e-9);
}

#[test]
fn resistance_clamps_its_fraction_and_has_none_for_an_empty_anchor() {
    let anchor = Rect::new(300.0, 150.0, 1260.0, 720.0);
    let view = Size::new(1800.0, 1030.0);
    let full = transition::resistance(1.0, &anchor, &view, 180.0, false);
    assert_eq!(
        transition::resistance(7.0, &anchor, &view, 180.0, false),
        full
    );
    let none = transition::Resistance {
        scale: 1.0,
        translate_y: 0.0,
    };
    assert_eq!(
        transition::resistance(-0.5, &anchor, &view, 180.0, false),
        none
    );
    assert_eq!(
        transition::resistance(f64::NEG_INFINITY, &anchor, &view, 180.0, true),
        none
    );
    let flat = Rect::new(300.0, 150.0, 1260.0, 0.0);
    assert_eq!(transition::resistance(0.5, &flat, &view, 180.0, true), none);
    // A length of 0 counts as 1.
    assert_eq!(
        transition::resistance(0.5, &anchor, &view, 0.0, true),
        transition::resistance(0.5, &anchor, &view, 1.0, true)
    );
}

#[test]
fn resistance_without_shrinking_room_only_moves_up() {
    // The view is as tall as the anchor: the scale does not change on the way in, so none is resisted.
    let anchor = Rect::new(100.0, 100.0, 200.0, 100.0);
    let view = Size::new(500.0, 100.0);
    let r = transition::resistance(0.4, &anchor, &view, 100.0, false);
    assert_eq!(r.scale, 1.0);
    // end_top = 150 - 100 * 0.5 / 2 = 125.
    assert_fuzzy(r.translate_y, -50.0, 1e-9);
}

#[test]
fn a_rect_resists_about_the_anchors_centre_and_moves_up() {
    let anchor = Rect::new(100.0, 100.0, 200.0, 100.0);
    let effect = transition::Resistance {
        scale: 0.5,
        translate_y: -20.0,
    };
    // The anchor's centre is (200, 150): (0, 0) goes to (100, 75 - 20); the size halves.
    assert_rect(
        transition::resisted(&Rect::new(0.0, 0.0, 50.0, 50.0), &anchor, &effect),
        Rect::new(100.0, 55.0, 25.0, 25.0),
    );
    // A scale of 1 with a move only moves.
    let up = transition::Resistance {
        scale: 1.0,
        translate_y: -7.0,
    };
    assert_rect(
        transition::resisted(&Rect::new(10.0, 20.0, 30.0, 40.0), &anchor, &up),
        Rect::new(10.0, 13.0, 30.0, 40.0),
    );
    // No effect hands the rect back, whatever it is.
    let none = transition::Resistance {
        scale: 1.0,
        translate_y: 0.0,
    };
    let odd = Rect::new(-3.0, 4.0, 0.0, -1.0);
    assert_eq!(transition::resisted(&odd, &anchor, &none), odd);
}

#[test]
fn settle_durations_by_distance_and_by_fling() {
    // Not a fling: |round((to - current) * 350 * 1.428571)|, at most 350. From 0.55: 0.45 * 500 = 225.
    let slow = transition::settle(Target::Recents, 0.55, 0.0, 300.0, false, false, Some(1.0));
    assert_close(slow.duration, 225.0);
    // All the way: 500, capped to 350.
    let all = transition::settle(Target::Recents, 0.0, 0.0, 300.0, false, false, Some(1.0));
    assert_close(all.duration, 350.0);
    // Already there: nothing to wait for.
    let there = transition::settle(Target::Recents, 1.0, 0.0, 300.0, false, false, Some(1.0));
    assert_eq!(there.duration, 0.0);
    // Back from 0.2: |round(-0.2 * 500)| = 100.
    let back = transition::settle(Target::None, 0.2, 0.0, 300.0, false, false, Some(1.0));
    assert_close(back.duration, 100.0);
    // Rounding is JavaScript's: 0.001 * 500 = 0.5 rounds up to 1.
    let tiny = transition::settle(Target::None, 0.001, 0.0, 300.0, false, false, Some(1.0));
    assert_close(tiny.duration, 1.0);
}

#[test]
fn a_fling_takes_twice_the_time_it_needs_for_the_rest_of_the_way() {
    let settle = |target, current, velocity, length, dp| {
        transition::settle(target, current, velocity, length, false, false, dp)
    };
    // Downwards flings count too: |(1 - 0.5) * 300 / -2| = 75, doubled.
    assert_close(
        settle(Target::Recents, 0.5, -2.0, 300.0, Some(1.0)).duration,
        150.0,
    );
    // A slow fling is capped at 350: round(300 / 0.6) = 500.
    assert_close(
        settle(Target::Recents, 0.0, 0.6, 300.0, Some(1.0)).duration,
        350.0,
    );
    // The distance rounds to whole ms before it is doubled: |0.3 * 300 / 1.7| = 52.94 -> 53.
    assert_close(
        settle(Target::None, 0.3, 1.7, 300.0, Some(1.0)).duration,
        106.0,
    );
    // Without a length there is nothing to compute from: the full 350.
    assert_close(
        settle(Target::Recents, 0.5, 2.0, 0.0, Some(1.0)).duration,
        350.0,
    );
    assert_close(
        settle(Target::Recents, 0.5, 2.0, -5.0, Some(1.0)).duration,
        350.0,
    );
}

#[test]
fn the_fling_speed_is_in_dp_and_defaults_to_one_px_per_dp() {
    let duration = |velocity, dp| {
        transition::settle(Target::Recents, 0.5, velocity, 300.0, false, false, dp).duration
    };
    // 0.6 px/ms is a fling at 1 px per dp (> 0.5) and not at 2 px per dp (> 1).
    assert_close(
        duration(0.6, Some(1.0)),
        350.0_f64.min(2.0 * round(150.0 / 0.6)),
    );
    assert_close(
        duration(0.6, Some(2.0)),
        350.0_f64.min(round(0.5 * 350.0 * transition::SWIPE_DURATION_MULTIPLIER)),
    );
    // No dp is 1.
    assert_eq!(duration(0.6, None), duration(0.6, Some(1.0)));
    assert_eq!(
        duration(0.5, None),
        duration(0.0, None),
        "exactly the threshold is no fling"
    );
}

#[test]
fn the_easing_follows_the_target_and_the_screen_and_atomic_means_opening() {
    let easing = |target, large, atomic| {
        transition::settle(target, 0.5, 0.0, 300.0, large, atomic, Some(1.0)).easing
    };
    assert_eq!(easing(Target::Recents, false, false), Easing::Overshoot);
    assert_eq!(
        easing(Target::Recents, true, false),
        Easing::AccelerateDecelerate
    );
    for target in [Target::Previous, Target::None] {
        for large in [false, true] {
            assert_eq!(easing(target, large, false), Easing::Decelerate);
            // Atomic only matters on the way to the overview.
            assert_eq!(easing(target, large, true), Easing::Decelerate);
        }
    }
    // An atomic opening is the same on every screen and ignores fling and progress.
    let atomic = Settle {
        to: 1.0,
        duration: 500.0,
        easing: Easing::Emphasized,
    };
    assert_eq!(
        transition::settle(Target::Recents, 0.7, 5.0, 300.0, true, true, None),
        atomic
    );
    assert_eq!(
        transition::settle(Target::Recents, 1.0, 0.0, 0.0, false, true, Some(3.0)),
        atomic
    );
    // An atomic way back is an ordinary settle to 0.
    let back = transition::settle(Target::Previous, 0.2, 0.0, 300.0, false, true, Some(1.0));
    assert_eq!(back.to, 0.0);
    assert_close(back.duration, 100.0);
}
