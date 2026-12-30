// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window/tests.rs (test: `settle_curves_are_the_qml_easing_table`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// HyperWM's own tests of `anim::Curve` and `anim::Tween` (`SpringValue` has tests/spring.rs): the curves against Qt's
// documented formulas, written out in the tests (Qt's easing equations are Penner's published ones), the Bézier spline
// of `transition::EMPHASIZED` against its cubic segments solved by bisection outside the code, and the tween against
// the timing HyperTK's `PropertyAnimation` and Behavior document (docs/OVERVIEW.md section 12.3).
//
// Owner (fleet Overview): unit overview-motion; docs/OVERVIEW.md section 12.6.

mod qt_numbers;

use std::f64::consts::PI;
use std::time::Duration;

use hyperwm_overview::anim::{Curve, Tween};
use hyperwm_overview::transition;
use qt_numbers::assert_fuzzy;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

#[test]
fn settle_curves_are_the_qml_easing_table() {
    let emphasized = Curve::from(transition::Easing::Emphasized);
    assert_eq!(emphasized.value(0.0), 0.0);
    assert!((emphasized.value(1.0) - 1.0).abs() < 1e-6);
    let half = |easing: transition::Easing| Curve::from(easing).value(0.5);
    assert_eq!(
        half(transition::Easing::AccelerateDecelerate),
        f64::from(hypertk_anim::Easing::InOutSine.value(0.5))
    );
    assert_eq!(
        half(transition::Easing::Overshoot),
        f64::from(hypertk_anim::Easing::OutBack { overshoot: 1.2 }.value(0.5))
    );
    assert_eq!(
        Curve::LAUNCH.value(0.5),
        f64::from(hypertk_anim::Easing::OutCubic.value(0.5))
    );
    assert_eq!(
        half(transition::Easing::Decelerate),
        f64::from(hypertk_anim::Easing::OutQuad.value(0.5))
    );
    assert_eq!(Curve::from(transition::Easing::Overshoot), Curve::OVERSHOOT);
    assert_eq!(Curve::from(transition::Easing::Decelerate), Curve::OutQuad);
}

// ---------------------------------------------------------------------------------------------------------------
// Curve.

fn grid() -> impl Iterator<Item = f64> {
    (0..=20).map(|i| f64::from(i) / 20.0)
}

#[test]
fn the_easing_map_is_the_shells() {
    assert_eq!(
        Curve::from(transition::Easing::Emphasized),
        Curve::Emphasized
    );
    assert_eq!(
        Curve::from(transition::Easing::AccelerateDecelerate),
        Curve::InOutSine
    );
    assert_eq!(
        Curve::from(transition::Easing::Overshoot),
        Curve::OutBack { overshoot: 1.2 }
    );
    assert_eq!(Curve::from(transition::Easing::Decelerate), Curve::OutQuad);
    assert_eq!(Curve::LAUNCH, Curve::OutCubic);
    assert_eq!(Curve::OVERSHOOT, Curve::OutBack { overshoot: 1.2 });
    // Qt's default overshoot for the navigation card's scale.
    assert_eq!(Curve::OUT_BACK, Curve::OutBack { overshoot: 1.70158 });
}

#[test]
fn the_curves_are_qts_formulas() {
    let out_back = |s: f64, t: f64| (t - 1.0) * (t - 1.0) * ((s + 1.0) * (t - 1.0) + s) + 1.0;
    for t in grid() {
        assert_fuzzy(Curve::Linear.value(t), t, 1e-6);
        assert_fuzzy(
            Curve::InOutSine.value(t),
            -((PI * t).cos() - 1.0) / 2.0,
            1e-6,
        );
        assert_fuzzy(Curve::OutCubic.value(t), 1.0 - (1.0 - t).powi(3), 1e-6);
        assert_fuzzy(Curve::InCubic.value(t), t.powi(3), 1e-6);
        assert_fuzzy(Curve::OutQuad.value(t), 1.0 - (1.0 - t).powi(2), 1e-6);
        assert_fuzzy(Curve::OVERSHOOT.value(t), out_back(1.2, t), 1e-6);
        assert_fuzzy(Curve::OUT_BACK.value(t), out_back(1.70158, t), 1e-5);
        assert_fuzzy(
            Curve::OutBack { overshoot: 0.0 }.value(t),
            out_back(0.0, t),
            1e-6,
        );
    }
}

#[test]
fn every_curve_goes_from_0_to_1_and_is_clamped_outside() {
    for curve in [
        Curve::Emphasized,
        Curve::InOutSine,
        Curve::OVERSHOOT,
        Curve::OUT_BACK,
        Curve::OutCubic,
        Curve::InCubic,
        Curve::OutQuad,
        Curve::Linear,
    ] {
        assert_eq!(curve.value(0.0), 0.0, "{curve:?}");
        assert_fuzzy(curve.value(1.0), 1.0, 1e-6);
        assert_eq!(curve.value(-0.5), 0.0, "{curve:?}");
        assert_fuzzy(curve.value(1.5), 1.0, 1e-6);
        assert_eq!(
            curve.value(f64::NAN),
            0.0,
            "{curve:?} NaN counts as the start"
        );
    }
}

#[test]
fn the_overshooting_curve_peaks_a_little_past_one() {
    // recents-spec.md section 4.2: the peak of OutBack 1.2 is about 1.053, at t of about 0.636.
    let mut peak = 0.0_f64;
    let mut at = 0.0;
    for i in 0..=1000 {
        let t = f64::from(i) / 1000.0;
        let v = Curve::OVERSHOOT.value(t);
        if v > peak {
            peak = v;
            at = t;
        }
    }
    assert_fuzzy(peak, 1.053, 0.001);
    assert_fuzzy(at, 0.636, 0.01);
    // The other curves never pass 1.
    for curve in [
        Curve::Emphasized,
        Curve::InOutSine,
        Curve::OutCubic,
        Curve::InCubic,
        Curve::OutQuad,
    ] {
        assert!(grid().all(|t| curve.value(t) <= 1.0 + 1e-6), "{curve:?}");
    }
}

// The segments of `transition::EMPHASIZED` as Qt's bezierCurve takes them (control, control, end per segment, the
// first from (0, 0)): (0, 0) .. (0.166666, 0.4), then .. (1, 1); y at x solved by bisection outside the code. The
// interpolator flattens the path (Android's PathInterpolator), so the tolerance is its 0.002.
#[test]
fn the_emphasized_curve_follows_its_two_segments() {
    for (x, y) in [
        (0.05, 0.020_608_488_606),
        (0.1, 0.093_479_871_43),
        (0.166_666, 0.4),
        (0.2, 0.635_701_449_143),
        (0.3, 0.840_468_566_482),
        (0.5, 0.950_612_462_641),
        (0.8, 0.994_801_248_713),
    ] {
        assert_fuzzy(Curve::Emphasized.value(x), y, 3e-3);
    }
}

#[test]
fn the_emphasized_curve_never_goes_backwards() {
    let mut last = 0.0;
    for i in 0..=1000 {
        let v = Curve::Emphasized.value(f64::from(i) / 1000.0);
        assert!(v >= last - 1e-9, "at {i}: {v} < {last}");
        last = v;
    }
    // It is fast at first and slow at the end.
    assert!(Curve::Emphasized.value(0.25) > 0.7);
}

// ---------------------------------------------------------------------------------------------------------------
// Tween.

/// The tolerance of a tweened value: HyperTK's fractions are `f32` (hypertk-anim's `Easing::value`), so a value is
/// good to about 1e-7 of its range.
const F32: f64 = 1e-5;

fn linear(duration_ms: f64) -> Tween {
    Tween::new(duration_ms, Curve::Linear)
}

#[test]
fn an_idle_tween_changes_nothing() {
    let mut tween = linear(100.0);
    let mut value = 7.0;
    assert!(!tween.running());
    assert!(!tween.tick(ms(1000), &mut value));
    assert_eq!(value, 7.0);
    assert_eq!(tween.to(), 0.0);
}

#[test]
fn the_first_tick_takes_the_start_time_and_value_and_shows_the_start_value() {
    let mut tween = linear(100.0);
    // The value may change between the start and the first tick: the tween starts from where it is then.
    let mut value = 12.0;
    tween.start(20.0);
    assert!(tween.running());
    assert_eq!(tween.to(), 20.0);
    assert!(!tween.tick(ms(5000), &mut value));
    assert_eq!(value, 12.0, "the first tick shows the start value");
    assert!(!tween.tick(ms(5050), &mut value));
    assert_fuzzy(value, 12.0 + 8.0 * 0.5, F32);
    assert!(!tween.tick(ms(5099), &mut value));
    assert_fuzzy(value, 12.0 + 8.0 * 0.99, F32);
    // It finishes on the tick that reaches the duration, exactly at its end, once.
    assert!(tween.tick(ms(5100), &mut value));
    assert_eq!(value, 20.0);
    assert!(!tween.running());
    assert!(!tween.tick(ms(5200), &mut value));
    assert_eq!(value, 20.0);
}

#[test]
fn a_late_tick_finishes_it_at_its_end() {
    let mut tween = linear(100.0);
    let mut value = 0.0;
    tween.start(50.0);
    assert!(!tween.tick(ms(0), &mut value));
    assert!(tween.tick(ms(900), &mut value));
    assert_eq!(value, 50.0);
}

#[test]
fn with_from_fixes_the_start_value_for_every_start() {
    let mut tween = Tween::new(100.0, Curve::Linear).with_from(1.0);
    let mut value = 99.0;
    tween.start(0.0);
    assert!(!tween.tick(ms(0), &mut value));
    assert_eq!(value, 1.0, "the first tick writes the fixed start value");
    assert!(!tween.tick(ms(25), &mut value));
    assert_fuzzy(value, 0.75, F32);
    // Another start begins at 1 again, not at the value it has.
    tween.start(0.0);
    value = 0.25;
    assert!(!tween.tick(ms(1000), &mut value));
    assert_eq!(value, 1.0);
}

#[test]
fn a_start_while_it_runs_starts_over_from_the_value_it_has() {
    let mut tween = linear(100.0);
    let mut value = 0.0;
    tween.start(100.0);
    tween.tick(ms(0), &mut value);
    tween.tick(ms(40), &mut value);
    assert_fuzzy(value, 40.0, F32);
    tween.start(0.0);
    assert!(tween.running());
    // The next tick is the first of a new run: it begins at 40 and takes the whole duration.
    tween.tick(ms(60), &mut value);
    assert_fuzzy(value, 40.0, F32);
    tween.tick(ms(110), &mut value);
    assert_fuzzy(value, 20.0, F32);
    assert!(tween.tick(ms(160), &mut value));
    assert_eq!(value, 0.0);
}

#[test]
fn the_curve_shapes_the_progress() {
    let mut tween = Tween::new(200.0, Curve::OutCubic);
    let mut value = 0.0;
    tween.start(8.0);
    tween.tick(ms(0), &mut value);
    tween.tick(ms(100), &mut value);
    // OutCubic at half: 1 - (1/2)^3 = 0.875.
    assert_fuzzy(value, 8.0 * 0.875, 1e-6);
    let mut tween = Tween::new(200.0, Curve::InCubic);
    let mut value = 0.0;
    tween.start(8.0);
    tween.tick(ms(0), &mut value);
    tween.tick(ms(100), &mut value);
    assert_fuzzy(value, 8.0 * 0.125, 1e-6);
}

#[test]
fn an_overshooting_curve_passes_the_end_and_still_ends_on_it() {
    let mut tween = Tween::new(100.0, Curve::OVERSHOOT);
    let mut value = 0.0;
    tween.start(10.0);
    tween.tick(ms(0), &mut value);
    tween.tick(ms(64), &mut value);
    assert!(value > 10.0);
    assert!(tween.tick(ms(100), &mut value));
    assert_eq!(value, 10.0);
}

#[test]
fn a_tween_of_no_duration_finishes_on_its_first_tick() {
    for duration in [0.0, -5.0] {
        let mut tween = linear(duration);
        let mut value = 3.0;
        tween.start(9.0);
        assert!(tween.tick(ms(10), &mut value));
        assert_eq!(value, 9.0);
        assert!(!tween.running());
    }
}

#[test]
fn a_tick_before_the_start_time_shows_the_start_value() {
    let mut tween = linear(100.0);
    let mut value = 2.0;
    tween.start(12.0);
    tween.tick(ms(500), &mut value);
    assert!(!tween.tick(ms(400), &mut value));
    assert_eq!(value, 2.0);
}

#[test]
fn complete_puts_the_value_at_the_end_only_if_it_ran() {
    let mut tween = linear(100.0);
    let mut value = 1.0;
    tween.complete(&mut value);
    assert_eq!(value, 1.0, "an idle tween leaves the value");
    tween.start(5.0);
    tween.complete(&mut value);
    assert_eq!(value, 5.0, "a started one that never ticked, too");
    assert!(!tween.running());
    tween.start(7.0);
    tween.tick(ms(0), &mut value);
    tween.tick(ms(30), &mut value);
    tween.complete(&mut value);
    assert_eq!(value, 7.0);
    assert!(!tween.tick(ms(40), &mut value));
}

#[test]
fn stop_leaves_the_value_where_it_is() {
    let mut tween = linear(100.0);
    let mut value = 0.0;
    tween.start(10.0);
    tween.tick(ms(0), &mut value);
    tween.tick(ms(50), &mut value);
    tween.stop();
    assert!(!tween.running());
    assert!(!tween.tick(ms(60), &mut value));
    assert_fuzzy(value, 5.0, F32);
}

#[test]
fn a_behavior_that_is_idle_starts_at_the_next_tick_unless_nothing_changes() {
    let mut tween = linear(100.0);
    let mut value = 4.0;
    // The value is already there: no animation.
    tween.behavior_to(ms(1000), 4.0, 4.0);
    assert!(!tween.running());
    // Else it starts at the next tick from the current value.
    tween.behavior_to(ms(1000), 4.0, 14.0);
    assert!(tween.running());
    assert_eq!(tween.to(), 14.0);
    tween.tick(ms(1016), &mut value);
    assert_eq!(value, 4.0);
    tween.tick(ms(1066), &mut value);
    assert_fuzzy(value, 9.0, F32);
}

#[test]
fn a_behavior_retargeted_while_it_runs_restarts_at_now_from_the_current_value() {
    let mut tween = linear(100.0);
    let mut value = 0.0;
    tween.start(10.0);
    tween.tick(ms(1000), &mut value);
    tween.tick(ms(1050), &mut value);
    assert_fuzzy(value, 5.0, F32);
    // Retargeted at 1050: it moves on the next tick, over the whole duration, from 5 to -5.
    tween.behavior_to(ms(1050), value, -5.0);
    assert_eq!(tween.to(), -5.0);
    tween.tick(ms(1100), &mut value);
    assert_fuzzy(value, 0.0, F32);
    assert!(!tween.tick(ms(1149), &mut value));
    assert!(tween.tick(ms(1150), &mut value));
    assert_eq!(value, -5.0);
}

#[test]
fn a_behavior_retargeted_to_the_target_it_aims_at_changes_nothing() {
    let mut tween = linear(100.0);
    let mut value = 0.0;
    tween.start(10.0);
    tween.tick(ms(1000), &mut value);
    tween.behavior_to(ms(1040), 4.0, 10.0);
    tween.tick(ms(1050), &mut value);
    assert_fuzzy(value, 5.0, F32);
    // Pending, too: still the first tick that starts it.
    let mut pending = linear(100.0);
    pending.start(10.0);
    pending.behavior_to(ms(1040), 0.0, 10.0);
    let mut other = 0.0;
    pending.tick(ms(2000), &mut other);
    pending.tick(ms(2050), &mut other);
    assert_fuzzy(other, 5.0, F32);
}

#[test]
fn a_finished_behavior_retargeted_starts_anew_at_the_next_tick() {
    let mut tween = linear(100.0);
    let mut value = 0.0;
    tween.start(10.0);
    tween.tick(ms(0), &mut value);
    assert!(tween.tick(ms(100), &mut value));
    tween.behavior_to(ms(120), value, 0.0);
    assert!(tween.running());
    tween.tick(ms(150), &mut value);
    assert_eq!(value, 10.0);
    tween.tick(ms(200), &mut value);
    assert_fuzzy(value, 5.0, F32);
}

#[test]
fn the_emphasized_tween_takes_its_duration_and_ends_on_target() {
    // The atomic opening: 500 ms on the emphasized curve.
    let mut tween = Tween::new(transition::ATOMIC_DURATION, Curve::Emphasized);
    let mut value = 0.0;
    tween.start(1.0);
    tween.tick(ms(0), &mut value);
    let mut finished_at = None;
    for t in (16..=600).step_by(16) {
        if tween.tick(ms(t), &mut value) {
            finished_at = Some(t);
            break;
        }
    }
    // The first tick at or after 500 ms: 512.
    assert_eq!(finished_at, Some(512));
    assert_eq!(value, 1.0);
}
